// A question a Settings page asks in the page before it does something (remove
// a printer, empty the Bin, go back to before an update, turn on remote
// login). While the box is open its way out has the keyboard focus; Esc
// anywhere in the box does what that button does; and after either, the focus
// goes back to the control that opened the box, so a keyboard user keeps
// their place. Going ahead leaves the focus to the page.
import { useEffect, useRef } from "preact/hooks";

export interface AskFocus {
  /** The box's way out (Cancel), focused as the box opens. */
  cancel: { current: HTMLButtonElement | null };
  /** Call as the box is asked for, with the control that asked (an event's currentTarget). */
  openedBy(control: EventTarget | null): void;
  /** Call as the box closes without going ahead: the focus goes back once it is gone. */
  returning(): void;
  /** The box's onKeyDown: Esc runs `dismiss`. */
  escape(dismiss: () => void): (e: KeyboardEvent) => void;
}

export function useAskFocus(open: boolean): AskFocus {
  const cancel = useRef<HTMLButtonElement>(null);
  const opener = useRef<HTMLElement | null>(null);
  const back = useRef(false);

  useEffect(() => {
    if (open) {
      cancel.current?.focus();
    } else if (back.current) {
      back.current = false;
      opener.current?.focus();
    }
  }, [open]);

  return {
    cancel,
    openedBy(control) {
      opener.current = control instanceof HTMLElement ? control : null;
    },
    returning() {
      back.current = true;
    },
    escape: (dismiss) => (e) => {
      if (e.key !== "Escape" || e.ctrlKey || e.altKey || e.metaKey || e.shiftKey) return;
      e.preventDefault();
      e.stopPropagation();
      dismiss();
    },
  };
}
