use clap::{Parser, Subcommand};
use floodgate::{Config, Server};
use std::{error::Error, path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(
    name = "floodgate",
    version,
    about = "Hold the surge, pass the stream. A reverse proxy against application-layer floods."
)]
struct Arguments {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    #[command(about = "Start the proxy")]
    Run {
        #[arg(short, long, default_value = "floodgate.toml")]
        config: PathBuf,
    },
    #[command(about = "Check a configuration file without starting")]
    Check {
        #[arg(short, long, default_value = "floodgate.toml")]
        config: PathBuf,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let outcome = match Arguments::parse().command {
        Command::Run { config } => run(config).await,
        Command::Check { config } => check(config),
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("floodgate: {error}");
            ExitCode::FAILURE
        }
    }
}

fn check(path: PathBuf) -> Result<(), Box<dyn Error>> {
    Config::load(&path)?;
    println!("{} is valid", path.display());
    Ok(())
}

async fn run(path: PathBuf) -> Result<(), Box<dyn Error>> {
    let config = Config::load(&path)?;
    let upstream = config.upstream.url.clone();
    let server = Server::bind(config).await?;
    println!(
        "floodgate is guarding {upstream} on http://{}",
        server.proxy_address()
    );
    if let Some(address) = server.admin_address() {
        println!("dashboard on http://{address}");
    }
    server
        .run(async {
            if tokio::signal::ctrl_c().await.is_err() {
                std::future::pending::<()>().await;
            }
        })
        .await;
    println!("floodgate stopped");
    Ok(())
}
