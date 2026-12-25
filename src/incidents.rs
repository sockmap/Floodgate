use crate::client::ClientKey;
use serde::Serialize;
use std::{
    collections::VecDeque,
    io::Write,
    sync::{
        Mutex, PoisonError,
        mpsc::{SyncSender, sync_channel},
    },
    time::{SystemTime, UNIX_EPOCH},
};

const REMEMBERED: usize = 100;
const LOG_QUEUE: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IncidentKind {
    Banned,
    BannedByHand,
    BanLifted,
    SlowHeaders,
    SlowBody,
    SlowReader,
    UpstreamFailed,
}

#[derive(Debug, Clone, Serialize)]
pub struct Incident {
    pub id: u64,
    pub at_ms: u64,
    pub kind: IncidentKind,
    pub client: Option<ClientKey>,
    pub detail: String,
    pub count: u64,
}

pub struct Incidents {
    recent: Mutex<Recent>,
    log: Option<SyncSender<String>>,
}

#[derive(Default)]
struct Recent {
    entries: VecDeque<Incident>,
    next_id: u64,
}

impl Incidents {
    pub fn new(log_to_stdout: bool) -> Self {
        Self {
            recent: Mutex::default(),
            log: log_to_stdout.then(start_log_writer),
        }
    }

    pub fn record(&self, kind: IncidentKind, client: Option<ClientKey>, detail: String) {
        let mut recent = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(last) = recent.entries.back_mut()
            && last.kind == kind
            && last.client == client
            && last.detail == detail
        {
            last.count += 1;
            last.at_ms = now_ms();
            return;
        }
        let incident = Incident {
            id: recent.next_id,
            at_ms: now_ms(),
            kind,
            client,
            detail,
            count: 1,
        };
        recent.next_id += 1;
        if let Some(log) = &self.log
            && let Ok(line) = serde_json::to_string(&incident)
        {
            let _ = log.try_send(line);
        }
        if recent.entries.len() == REMEMBERED {
            recent.entries.pop_front();
        }
        recent.entries.push_back(incident);
    }

    pub fn latest(&self, count: usize) -> Vec<Incident> {
        let recent = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
        recent.entries.iter().rev().take(count).cloned().collect()
    }
}

fn start_log_writer() -> SyncSender<String> {
    let (sender, receiver) = sync_channel::<String>(LOG_QUEUE);
    std::thread::spawn(move || {
        for line in receiver {
            if writeln!(std::io::stdout().lock(), "{line}").is_err() {
                return;
            }
        }
    });
    sender
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeats_are_folded_into_one_entry() {
        let incidents = Incidents::new(false);
        for _ in 0..5 {
            incidents.record(IncidentKind::UpstreamFailed, None, "refused".into());
        }
        incidents.record(IncidentKind::BanLifted, None, String::new());
        let latest = incidents.latest(10);
        assert_eq!(latest.len(), 2);
        assert_eq!(latest[1].count, 5);
    }

    #[test]
    fn memory_is_bounded() {
        let incidents = Incidents::new(false);
        for index in 0..1000 {
            incidents.record(IncidentKind::SlowBody, None, index.to_string());
        }
        let latest = incidents.latest(usize::MAX);
        assert_eq!(latest.len(), REMEMBERED);
        assert_eq!(latest[0].detail, "999");
    }
}
