import type { ComponentProps } from "react";
import { cn } from "../../lib/cn";

const VARIANTS = {
  strong: "bg-strong text-on-strong hover:opacity-90",
  quiet: "border border-line bg-surface text-ink hover:bg-raised",
  bare: "text-soft hover:bg-raised hover:text-ink",
};

type Props = ComponentProps<"button"> & { variant?: keyof typeof VARIANTS };

export function Button({ variant = "quiet", className, ...props }: Props) {
  return (
    <button
      type="button"
      className={cn(
        "inline-flex min-h-9 cursor-pointer items-center justify-center gap-1.5 rounded-md px-3 text-sm font-medium whitespace-nowrap transition active:translate-y-px disabled:cursor-not-allowed disabled:opacity-50",
        VARIANTS[variant],
        className,
      )}
      {...props}
    />
  );
}
