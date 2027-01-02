// The line at the bottom: an alarm or a timer in the person's own words. The ringer reads them; what
// it doesn't understand stays here, with its answer below. An hour that could be in either half of
// the day is asked about ("Morning or evening?"), with a button for each time, and nothing is set
// until one is pressed.
import { Button } from "@plutos/app/components/Button";
import { Words } from "./parts";
import { MAX_SENTENCE } from "./entry";
import type { Clock } from "./state";

export function Say({ clock }: { clock: Clock }) {
  const text = clock.kept.line;
  return (
    <>
      <form
        class="ask"
        onSubmit={(e) => {
          e.preventDefault();
          if (text.trim() === "") clock.focus("line");
          else clock.say(text.trim());
        }}
      >
        <input
          type="text"
          data-at="line"
          data-pap-key="clock.line"
          aria-label="An alarm or a timer, in your own words"
          placeholder="Wake me at 8 tomorrow"
          autocomplete="off"
          maxLength={MAX_SENTENCE}
          value={text}
          onInput={(e) => {
            clock.keep({ line: e.currentTarget.value });
            clock.unsay("line");
          }}
        />
        <button type="submit" class="send" aria-label="Set it" data-pap-key="clock.set_it">
          <svg viewBox="0 0 24 24" aria-hidden="true">
            <path d="M12 19V5M6 11l6-6 6 6" />
          </svg>
        </button>
      </form>
      <Words clock={clock} at="line" />
      {clock.which && (
        <div class="which" role="group" aria-label={clock.which.question}>
          <p role="alert">{clock.which.question}</p>
          <div class="actions">
            <Button data-at="which-am" data-pap-key="clock.line.am" onClick={() => clock.say(clock.which!.text, "am")}>
              {clock.which.am}
            </Button>
            <Button data-at="which-pm" data-pap-key="clock.line.pm" onClick={() => clock.say(clock.which!.text, "pm")}>
              {clock.which.pm}
            </Button>
          </div>
        </div>
      )}
    </>
  );
}
