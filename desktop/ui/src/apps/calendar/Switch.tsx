// An on/off switch, as Clock's: a button with the switch role; calendar.css draws it.

export function Switch({ label, on, off, papKey, onChange }: { label: string; on: boolean; off?: boolean; papKey?: string; onChange(on: boolean): void }) {
  return (
    <button
      type="button"
      role="switch"
      class="switch"
      aria-label={label}
      aria-checked={on ? "true" : "false"}
      aria-disabled={off ? "true" : undefined}
      data-pap-key={papKey}
      onClick={() => {
        if (!off) onChange(!on);
      }}
    />
  );
}
