import type { ReactNode } from "react";
import { cn } from "../../lib/cn";

type Props = {
  title: string;
  note?: string;
  action?: ReactNode;
  className?: string;
  children: ReactNode;
};

export function Panel({ title, note, action, className, children }: Props) {
  return (
    <section
      aria-label={title}
      className={cn("min-w-0 rounded-xl border border-line bg-surface p-4 sm:p-5", className)}
    >
      <header className="mb-4 flex min-h-9 flex-wrap items-start justify-between gap-x-4 gap-y-2">
        <div>
          <h2 className="font-sign text-xl leading-tight font-semibold">{title}</h2>
          {note && <p className="text-sm text-soft">{note}</p>}
        </div>
        {action}
      </header>
      {children}
    </section>
  );
}

export function Empty({ icon, children }: { icon: ReactNode; children: ReactNode }) {
  return (
    <div className="flex flex-col items-center gap-2 rounded-lg bg-raised px-4 py-8 text-center text-sm text-soft">
      {icon}
      <p className="max-w-xs">{children}</p>
    </div>
  );
}
