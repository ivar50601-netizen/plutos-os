// Messages: Matrix chats, read and answered by the person, with end-to-end
// encryption kept on (SPEC-0035's first slice; the drawing is plutos-KB's
// design/messages).
//
// - Signing in sends only the server and the user name. The password is asked
//   by the desktop's own field, above this window; this page never has it.
// - The page publishes its own PAP tree (startPap), so the marks below hold.
// - Each chat has "Let the assistant read this chat", off until the person
//   turns it on. While it is off, the chat's words, its preview and its field
//   are marked data-pap-secure: the assistant can't read them, on screen or
//   as text, and can't type into the field. A secure element stays secure for
//   its lifetime, so turning the switch on draws new ones (their keys change).
// - Only the person's Send button sends.
// - The page asks `messages_changes` in a loop; the backend answers when
//   something new arrived (or after 20 seconds), and the page reads again.
import { useEffect, useRef, useState } from "preact/hooks";
import type { MessagesCall } from "./gen/MessagesCall";
import type { MessagesChatReply } from "./gen/MessagesChatReply";
import type { MessagesRoom } from "./gen/MessagesRoom";
import type { MessagesStateReply } from "./gen/MessagesStateReply";
import { call } from "@plutos/app/appbridge";
import { startApp } from "@plutos/app";
import { startPap } from "@plutos/app/frame/pap";
import "./messages.css";

const ask = (c: MessagesCall): Promise<unknown> => call<MessagesCall>(c);
const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

export const NOT_SUPPORTED =
  "WhatsApp, Signal and iMessage. They don't let other apps read or send your messages, so Plutos can't connect to them.";

/** "18:02" today, "Tue" this week, "12 Dec" before. */
export function when(ts: number | null, now: Date = new Date()): string {
  if (ts === null || ts <= 0) return "";
  const d = new Date(ts);
  if (d.toDateString() === now.toDateString()) {
    return d.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
  }
  const days = (now.getTime() - d.getTime()) / 86_400_000;
  if (days < 6) return d.toLocaleDateString(undefined, { weekday: "short" });
  return d.toLocaleDateString(undefined, { day: "numeric", month: "short" });
}

/** "Encrypted · 4 people", "Not encrypted · 2 people". */
export function about(encrypted: boolean, people: number): string {
  const who = people === 1 ? "1 person" : `${people} people`;
  return `${encrypted ? "Encrypted" : "Not encrypted"} · ${who}`;
}

function SignIn({ onSignedIn }: { onSignedIn(s: MessagesStateReply): void }) {
  const [server, setServer] = useState("matrix.org");
  const [user, setUser] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const submit = (e: Event): void => {
    e.preventDefault();
    if (busy) return;
    setBusy(true);
    setError(null);
    ask({ call: "messages_sign_in", args: { server, user } })
      .then((r) => onSignedIn(r as MessagesStateReply))
      .catch((err: unknown) => setError(words(err)))
      .finally(() => setBusy(false));
  };
  return (
    <main class="signin">
      <form onSubmit={submit} aria-labelledby="signin-title">
        <h1 id="signin-title">Sign in to Matrix</h1>
        <p class="quiet">Matrix is an open chat network. Use the server your account is on.</p>
        <label>
          Server
          <input
            class="field"
            value={server}
            autocomplete="off"
            spellcheck={false}
            onInput={(e) => setServer(e.currentTarget.value)}
          />
        </label>
        <label>
          User name
          <input
            class="field"
            value={user}
            placeholder="rosa"
            autocomplete="username"
            spellcheck={false}
            onInput={(e) => setUser(e.currentTarget.value)}
          />
        </label>
        {error !== null ? (
          <p class="error" role="alert">
            {error}
          </p>
        ) : null}
        <p>
          <button type="submit" class="go" aria-disabled={busy ? "true" : undefined}>
            Sign in…
          </button>
        </p>
        <p class="quiet small">Your password is asked next, in a field Plutos draws. Only your session is kept, in this computer's keyring.</p>
      </form>
      <p class="note">
        <strong>Not supported:</strong> {NOT_SUPPORTED}
      </p>
    </main>
  );
}

function ChatRow({ room, chosen, onOpen }: { room: MessagesRoom; chosen: boolean; onOpen(): void }) {
  const preview = room.invited ? "Invited you" : (room.last ?? "");
  return (
    <li>
      <button type="button" class={chosen ? "row chosen" : "row"} aria-current={chosen ? "true" : undefined} onClick={onOpen}>
        <span class="avatar" aria-hidden="true">
          {(room.name.trim()[0] ?? "?").toUpperCase()}
        </span>
        <span class="row-text">
          <span class="row-top">
            <span class="row-name" dir="auto">
              {room.name}
            </span>
            <span class="row-when">{when(room.ts)}</span>
          </span>
          {room.assistant || room.invited ? (
            <span class="row-last" dir="auto" key="open">
              {preview}
            </span>
          ) : (
            <span class="row-last" dir="auto" key={`secure-${room.room}`} data-pap-secure="">
              {preview}
            </span>
          )}
        </span>
      </button>
    </li>
  );
}

function Chat({ chat, onChanged }: { chat: MessagesChatReply; onChanged(): void }) {
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const end = useRef<HTMLDivElement>(null);
  useEffect(() => end.current?.scrollIntoView?.({ block: "end" }), [chat.items.length, chat.room]);

  const run = (p: Promise<unknown>, after?: () => void): void => {
    setBusy(true);
    setError(null);
    p.then(() => {
      after?.();
      onChanged();
    })
      .catch((e: unknown) => setError(words(e)))
      .finally(() => setBusy(false));
  };
  const send = (e: Event): void => {
    e.preventDefault();
    if (busy || text.trim() === "") return;
    run(ask({ call: "messages_send", args: { room: chat.room, text } }), () => setText(""));
  };
  const on = chat.assistant;
  // A chat that is off is secure for PAP: its words, and its field.
  const secure = on ? {} : { "data-pap-secure": "" };
  const k = `${chat.room}:${on ? "on" : "off"}`;

  return (
    <section class="chat" aria-labelledby="chat-title">
      <header class="chat-head">
        <h2 id="chat-title" dir="auto">
          {chat.name}
        </h2>
        <p class="quiet small">
          {chat.encrypted ? <span class="dot" aria-hidden="true" /> : null}
          {about(chat.encrypted, chat.people)}
        </p>
      </header>
      {chat.invited ? (
        <div class="invite">
          <p>You're invited to this chat.</p>
          <button type="button" class="go" onClick={() => run(ask({ call: "messages_join", args: { room: chat.room } }))}>
            Join
          </button>
        </div>
      ) : (
        <>
          <button
            type="button"
            role="switch"
            class="let"
            aria-checked={on ? "true" : "false"}
            onClick={() => run(ask({ call: "messages_set_assistant", args: { room: chat.room, on: !on } }))}
          >
            <span class="let-words">
              Let the assistant read this chat
              <span class="quiet small">
                {on ? "On: the assistant may read this chat when you ask it to." : "Off: the assistant can't see or type in this chat."}
              </span>
            </span>
            <span class="switch" aria-hidden="true" />
          </button>
          <div class="log" role="log" aria-label="Messages" key={k} {...secure}>
            {chat.items.length === 0 ? <p class="quiet">No messages yet.</p> : null}
            {chat.items.map((m, i) => (
              <div key={m.id !== "" ? m.id : `at-${i}`} class={m.mine ? "msg mine" : m.text === null ? "msg cant" : "msg"}>
                {m.mine ? null : (
                  <span class="sender" dir="auto">
                    {m.sender}
                  </span>
                )}
                <span dir="auto">{m.text ?? "This message can't be read on this computer yet."}</span>
              </div>
            ))}
            <div ref={end} />
          </div>
          {error !== null ? (
            <p class="error" role="alert">
              {error}
            </p>
          ) : null}
          <form class="compose" onSubmit={send}>
            <input
              key={k}
              class="field"
              value={text}
              aria-label={`Message ${chat.name}`}
              placeholder={`Message ${chat.name}`}
              autocomplete="off"
              onInput={(e) => setText(e.currentTarget.value)}
              {...secure}
            />
            <button type="submit" class="go" aria-disabled={busy || text.trim() === "" ? "true" : undefined}>
              Send
            </button>
          </form>
        </>
      )}
    </section>
  );
}

function SignOut({ user, onDone, onCancel }: { user: string; onDone(s: MessagesStateReply): void; onCancel(): void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const go = (): void => {
    setBusy(true);
    setError(null);
    ask({ call: "messages_sign_out" })
      .then((r) => onDone(r as MessagesStateReply))
      .catch((e: unknown) => setError(words(e)))
      .finally(() => setBusy(false));
  };
  return (
    <div class="shade">
      <div class="ask" role="dialog" aria-modal="true" aria-labelledby="out-title">
        <h2 id="out-title">Sign out of {user}?</h2>
        <p>
          This computer's session, encryption keys and saved messages are removed. Encrypted messages can be read here again
          only if your account has key backup set up on another device.
        </p>
        {error !== null ? (
          <p class="error" role="alert">
            {error}
          </p>
        ) : null}
        <p class="acts">
          <button type="button" class="word" onClick={onCancel}>
            Cancel
          </button>
          <button type="button" class="go" aria-disabled={busy ? "true" : undefined} onClick={() => !busy && go()}>
            Sign out
          </button>
        </p>
      </div>
    </div>
  );
}

function Chats({ user, onSignedOut }: { user: string; onSignedOut(s: MessagesStateReply): void }) {
  const [rooms, setRooms] = useState<MessagesRoom[] | null>(null);
  const [open, setOpen] = useState<string | null>(null);
  const [chat, setChat] = useState<MessagesChatReply | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [leaving, setLeaving] = useState(false);
  const openRef = useRef<string | null>(null);
  openRef.current = open;

  const refresh = (): void => {
    ask({ call: "messages_rooms" }).then(
      (r) => {
        setRooms(r as MessagesRoom[]);
        setError(null);
      },
      (e: unknown) => setError(words(e)),
    );
    const room = openRef.current;
    if (room !== null) {
      ask({ call: "messages_read", args: { room } }).then(
        (r) => openRef.current === room && setChat(r as MessagesChatReply),
        (e: unknown) => setError(words(e)),
      );
    }
  };

  useEffect(() => {
    let live = true;
    let after = 0;
    refresh();
    const loop = async (): Promise<void> => {
      while (live) {
        try {
          const n = (await ask({ call: "messages_changes", args: { after } })) as number;
          if (!live) return;
          if (n > after) {
            after = n;
            refresh();
          } else {
            await new Promise((r) => setTimeout(r, 1000));
          }
        } catch {
          await new Promise((r) => setTimeout(r, 5000));
        }
      }
    };
    void loop();
    return () => {
      live = false;
    };
  }, []);

  const choose = (room: string): void => {
    setOpen(room);
    openRef.current = room;
    setChat(null);
    refresh();
  };

  return (
    <div class="chats">
      <nav class="list" aria-label="Chats">
        <p class="who">
          <span dir="auto">{user}</span> <span class="quiet">·</span>{" "}
          <button type="button" class="word" onClick={() => setLeaving(true)}>
            Sign out…
          </button>
        </p>
        {rooms === null ? (
          <p class="quiet pad" role="status">
            Loading chats…
          </p>
        ) : rooms.length === 0 ? (
          <p class="quiet pad">No chats yet. When someone invites you, the chat shows here.</p>
        ) : (
          <ul>
            {rooms.map((r) => (
              <ChatRow key={r.room} room={r} chosen={r.room === open} onOpen={() => choose(r.room)} />
            ))}
          </ul>
        )}
      </nav>
      <div class="pane">
        {error !== null ? (
          <p class="error pad" role="alert">
            {error}
          </p>
        ) : null}
        {chat !== null ? (
          <Chat chat={chat} onChanged={refresh} />
        ) : open !== null ? (
          <p class="quiet pad" role="status">
            Opening…
          </p>
        ) : (
          <p class="quiet pad">Choose a chat.</p>
        )}
      </div>
      {leaving ? <SignOut user={user} onCancel={() => setLeaving(false)} onDone={onSignedOut} /> : null}
    </div>
  );
}

function Messages() {
  const [state, setState] = useState<MessagesStateReply | null>(null);
  const [error, setError] = useState<string | null>(null);
  // The page's own tree for PAP, with the secure marks above. Without it the
  // window would be read through the accessibility bridge, which can't tell
  // a chat that is off from one that is on.
  useEffect(() => void startPap(), []);
  useEffect(() => {
    ask({ call: "messages_state" }).then(
      (r) => setState(r as MessagesStateReply),
      (e: unknown) => setError(words(e)),
    );
  }, []);
  if (error !== null) {
    return (
      <main class="signin">
        <p class="error" role="alert">
          {error}
        </p>
      </main>
    );
  }
  if (state === null) {
    return (
      <main class="signin">
        <p class="quiet" role="status">
          Opening…
        </p>
      </main>
    );
  }
  if (state.account === null) return <SignIn onSignedIn={setState} />;
  return <Chats key={state.account.user} user={state.account.user} onSignedOut={setState} />;
}

startApp(() => <Messages />, { look: "light" });
