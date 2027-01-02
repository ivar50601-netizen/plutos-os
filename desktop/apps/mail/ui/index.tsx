// Mail, slice 1 (SPEC-0034; the drawing is design/mail-app in the KB):
// accounts that sign in with an app password, folders, the newest mails of a
// folder, one mail read, and writing and sending.
//
// - The app password is never typed here: "Continue" asks the backend, which
//   opens the host's own password box and keeps the password in the keyring.
// - A mail's HTML is never parsed here. The backend cleans it and sends it
//   as a tree of a few formatting elements and text (MailNode), which this
//   page draws with its own elements: words from a mail only ever become
//   text. Links come as numbers. One opens only after the page has shown its
//   real address and the person pressed Open; the backend opens it by number.
// - Sending always asks "Send this mail?" first.
import { createElement, type ComponentChildren, type JSX } from "preact";
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import type { MailAccount } from "./gen/MailAccount";
import type { MailAccountAddReply } from "./gen/MailAccountAddReply";
import type { MailAccountSpec } from "./gen/MailAccountSpec";
import type { MailAccountsReply } from "./gen/MailAccountsReply";
import type { MailCall } from "./gen/MailCall";
import type { MailDraft } from "./gen/MailDraft";
import type { MailFolder } from "./gen/MailFolder";
import type { MailFoldersReply } from "./gen/MailFoldersReply";
import type { MailListReply } from "./gen/MailListReply";
import type { MailMessage } from "./gen/MailMessage";
import type { MailNode } from "./gen/MailNode";
import type { MailSendReply } from "./gen/MailSendReply";
import type { MailSummary } from "./gen/MailSummary";
import { call } from "@plutos/app/appbridge";
import { startApp } from "@plutos/app";
import { startPap } from "@plutos/app/frame/pap";
import "./mail.css";

const ask = (c: MailCall): Promise<unknown> => call<MailCall>(c);
const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));
/** The backend's words when a server refuses the app password. */
const SIGN_IN = "didn't accept the user name or app password";

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const DAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/** "18:05" today, "Yesterday", a weekday this week, "24 Dec", "24 Dec 2025". */
export function when(seconds: number, now: Date = new Date()): string {
  if (!seconds) return "";
  const d = new Date(seconds * 1000);
  const day = (x: Date): number => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const ago = Math.round((day(now) - day(d)) / 86_400_000);
  if (ago === 0) return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
  if (ago === 1) return "Yesterday";
  if (ago > 1 && ago < 7) return DAYS[d.getDay()] ?? "";
  const dm = `${d.getDate()} ${MONTHS[d.getMonth()] ?? ""}`;
  return d.getFullYear() === now.getFullYear() ? dm : `${dm} ${d.getFullYear()}`;
}

/** "Thu 24 Dec, 18:05". */
export function longWhen(seconds: number): string {
  if (!seconds) return "";
  const d = new Date(seconds * 1000);
  const t = `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
  return `${(DAYS[d.getDay()] ?? "").slice(0, 3)} ${d.getDate()} ${MONTHS[d.getMonth()] ?? ""}, ${t}`;
}

/** "84 KB". */
export function size(bytes: number): string {
  if (bytes < 1024) return `${bytes} bytes`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1).replace(/\.0$/, "")} MB`;
}

/** "Re: Saturday", once. */
export function reSubject(s: string): string {
  return /^re:/i.test(s.trim()) ? s.trim() : `Re: ${s.trim()}`;
}

/** Addresses typed with commas or semicolons, one a person. */
export function people(text: string): string[] {
  return text
    .split(/[,;]/)
    .map((p) => p.trim())
    .filter((p) => p !== "");
}

function Alert({ text, children }: { text: string; children?: JSX.Element | null }) {
  return (
    <div class="alert" role="alert">
      <p class="alert-line">
        <span class="dot needs" aria-hidden="true" />
        {text}
      </p>
      {children}
    </div>
  );
}

// A status's words go in a span: the PAP tree takes a Status's name from
// nothing, so bare text in it would be lost to the assistant.

// ---- adding an account

const EMPTY: MailAccountSpec = {
  name: "",
  address: "",
  imap_host: "",
  imap_port: 993,
  smtp_host: "",
  smtp_port: 465,
  user: "",
};

function Field(props: {
  label: string;
  value: string;
  onInput(v: string): void;
  wide?: boolean;
  name: string;
  inputMode?: "numeric" | "email" | "text";
}) {
  return (
    <label class={props.wide ? "field wide" : "field"}>
      <span>{props.label}</span>
      <input
        type="text"
        name={props.name}
        value={props.value}
        inputMode={props.inputMode}
        autoComplete="off"
        spellcheck={false}
        onInput={(e) => props.onInput((e.target as HTMLInputElement).value)}
      />
    </label>
  );
}

function AddAccount({ first, onAdded, onCancel }: { first: boolean; onAdded(a: MailAccount): void; onCancel?(): void }) {
  const [spec, setSpec] = useState<MailAccountSpec>(EMPTY);
  const [userTouched, setUserTouched] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const set = (k: keyof MailAccountSpec, v: string): void => {
    setSpec((s) => {
      const next = { ...s, [k]: k.endsWith("_port") ? Number(v.replace(/\D/g, "").slice(0, 5)) || 0 : v };
      if (k === "address" && !userTouched) next.user = v;
      return next;
    });
    if (k === "user") setUserTouched(true);
  };
  const submit = (e: Event): void => {
    e.preventDefault();
    if (busy) return;
    setBusy(true);
    setError(null);
    setNote("Type the app password in the box Plutos opened.");
    ask({ call: "mail_account_add", args: { account: spec } }).then(
      (r) => {
        setBusy(false);
        const added = (r as MailAccountAddReply).account;
        if (added) onAdded(added);
        else setNote("Nothing was saved.");
      },
      (err: unknown) => {
        setBusy(false);
        setNote(null);
        setError(words(err));
      },
    );
  };
  return (
    <main class="add">
      <form class="add-form" onSubmit={submit} aria-labelledby="add-title">
        <h1 id="add-title">{first ? "Add a mail account" : "Add another account"}</h1>
        <p class="quiet">
          Mail works with any account that has IMAP and SMTP, with an app password from your mail provider. Gmail and Outlook sign-in come
          later.
        </p>
        <div class="row">
          <Field label="Your name" name="name" value={spec.name} onInput={(v) => set("name", v)} />
          <Field label="Email address" name="address" inputMode="email" value={spec.address} onInput={(v) => set("address", v)} />
        </div>
        <div class="row">
          <Field label="Incoming mail (IMAP) server" name="imap_host" wide value={spec.imap_host} onInput={(v) => set("imap_host", v)} />
          <Field label="Port" name="imap_port" inputMode="numeric" value={String(spec.imap_port || "")} onInput={(v) => set("imap_port", v)} />
        </div>
        <div class="row">
          <Field label="Outgoing mail (SMTP) server" name="smtp_host" wide value={spec.smtp_host} onInput={(v) => set("smtp_host", v)} />
          <Field label="Port" name="smtp_port" inputMode="numeric" value={String(spec.smtp_port || "")} onInput={(v) => set("smtp_port", v)} />
        </div>
        <div class="row">
          <Field label="User name" name="user" wide value={spec.user} onInput={(v) => set("user", v)} />
        </div>
        <p class="quiet small">
          Next you type the app password in Plutos's own box, not in this page. It is kept in the keyring on this computer, never in a file,
          and the assistant never sees it.
        </p>
        {error !== null ? <Alert text={error} /> : null}
        {note !== null ? (
          <p class="note" role="status">
            <span>{note}</span>
          </p>
        ) : null}
        <div class="actions">
          {onCancel ? (
            <button type="button" class="quiet-btn" onClick={onCancel}>
              Cancel
            </button>
          ) : null}
          <button type="submit" class="go" aria-disabled={busy ? "true" : undefined}>
            Continue
          </button>
        </div>
      </form>
    </main>
  );
}

// ---- reading

/** The elements a mail's formatted part may have (the backend's TAGS). */
const TAGS = new Set([
  "a", "abbr", "b", "blockquote", "br", "caption", "code", "dd", "del", "div", "dl", "dt", "em", "h1",
  "h2", "h3", "h4", "h5", "h6", "hr", "i", "ins", "kbd", "li", "mark", "ol", "p", "pre", "q", "s",
  "small", "span", "strong", "sub", "sup", "table", "tbody", "td", "tfoot", "th", "thead", "tr", "u",
  "ul",
]);

/** Draws a mail's formatted part: text as text, and only the elements in
 * TAGS, with no attributes but a link's number. A mail's headings sit under
 * the subject's, so they are drawn as bold paragraphs. */
export function drawMail(nodes: MailNode[], onLink: (n: number, words: string) => void): ComponentChildren {
  return nodes.map((n, i) => {
    if (typeof n === "string") return n;
    const kids = drawMail(n.children, onLink);
    if (!TAGS.has(n.tag)) return kids;
    if (/^h[1-6]$/.test(n.tag)) return createElement("p", { key: i, class: "mail-heading" }, kids);
    if (n.tag === "a") {
      if (n.link === null) return createElement("span", { key: i }, kids);
      const link = n.link;
      return createElement(
        "a",
        {
          key: i,
          href: `#mail-link-${link}`,
          onClick: (e: MouseEvent) => {
            e.preventDefault();
            onLink(link, ((e.currentTarget as HTMLElement).textContent ?? "").trim());
          },
        },
        kids,
      );
    }
    if (n.tag === "br" || n.tag === "hr") return createElement(n.tag, { key: i });
    return createElement(n.tag, { key: i }, kids);
  });
}

function Reader({
  account,
  message,
  onReply,
}: {
  account: MailAccount;
  message: MailMessage;
  onReply(m: MailMessage): void;
}) {
  const hasBoth = message.text !== null && message.html !== null;
  const [formatted, setFormatted] = useState(message.text === null);
  const [link, setLink] = useState<{ n: number; text: string } | null>(null);
  const [linkError, setLinkError] = useState<string | null>(null);
  useEffect(() => {
    setFormatted(message.text === null);
    setLink(null);
    setLinkError(null);
  }, [message]);
  const onLink = (n: number, text: string): void => {
    setLinkError(null);
    setLink({ n, text });
  };
  const open = (): void => {
    if (!link) return;
    ask({ call: "mail_open_link", args: { link: link.n } }).then(
      () => setLink(null),
      (e: unknown) => setLinkError(words(e)),
    );
  };
  const showHtml = message.html !== null && formatted;
  const to = message.to.length === 1 && message.to[0]?.includes(account.address) ? "to you" : `to ${message.to.join(", ")}`;
  return (
    <article class="reader" aria-labelledby="subject">
      <div class="reader-head">
        <h2 id="subject" dir="auto">
          {message.subject || "(No subject)"}
        </h2>
        <button type="button" class="quiet-btn blue" data-pap-key="mail.reply" onClick={() => onReply(message)}>
          Reply
        </button>
      </div>
      <p class="from">
        <span class="who" dir="auto">
          {message.from}
        </span>{" "}
        &lt;{message.from_address}&gt; · {to}
        {message.date ? ` · ${longWhen(message.date)}` : ""}
      </p>
      {message.remote_pictures > 0 ? (
        <p class="hidden-pictures" role="status">
          <span class="dot needs" aria-hidden="true" />
          <span>
            {message.remote_pictures === 1
              ? "1 picture from the internet is hidden, because it can tell the sender you opened this."
              : `${message.remote_pictures} pictures from the internet are hidden, because they can tell the sender you opened this.`}
          </span>
        </p>
      ) : null}
      {hasBoth ? (
        <div class="toggle" role="radiogroup" aria-label="Show">
          <button type="button" role="radio" aria-checked={formatted} onClick={() => setFormatted(true)}>
            Formatted
          </button>
          <button type="button" role="radio" aria-checked={!formatted} onClick={() => setFormatted(false)}>
            Plain text
          </button>
        </div>
      ) : null}
      {showHtml ? (
        <div class="body html">{drawMail(message.html ?? [], onLink)}</div>
      ) : (
        <div class="body text" dir="auto">
          {message.text ?? ""}
        </div>
      )}
      {link !== null ? (
        <div class="dialog inline" role="dialog" aria-labelledby="link-title" aria-describedby="link-where">
          <p id="link-title" class="dialog-title">
            Open this link in the browser?
          </p>
          <p class="quiet small">The link says “{link.text}” and goes to:</p>
          <p id="link-where" class="where">
            {message.links[link.n] ?? ""}
          </p>
          {linkError !== null ? <Alert text={linkError} /> : null}
          <div class="actions">
            <button type="button" class="quiet-btn" onClick={() => setLink(null)}>
              Cancel
            </button>
            <button type="button" class="go" onClick={open}>
              Open
            </button>
          </div>
        </div>
      ) : null}
      {message.attachments.length > 0 ? (
        <p class="attachments">
          {message.attachments.length === 1 ? "1 attachment: " : `${message.attachments.length} attachments: `}
          {message.attachments.map((a) => `${a.name}, ${size(a.size)}`).join("; ")}
        </p>
      ) : null}
    </article>
  );
}

// ---- writing

interface Writing {
  to: string;
  cc: string;
  subject: string;
  body: string;
  inReplyTo: string | null;
}

function Write({
  account,
  start,
  onDone,
  onDiscard,
}: {
  account: MailAccount;
  start: Writing;
  onDone(words: string): void;
  onDiscard(): void;
}) {
  const [w, setW] = useState<Writing>(start);
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const sendRef = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    if (!confirm) return;
    sendRef.current?.focus();
    // Escape is Keep writing, wherever the keyboard is.
    const onKey = (e: KeyboardEvent): void => {
      if (e.key === "Escape") setConfirm(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [confirm]);
  const draft = (): MailDraft => ({
    to: people(w.to),
    cc: people(w.cc),
    subject: w.subject,
    body: w.body,
    in_reply_to: w.inReplyTo,
  });
  const send = (): void => {
    if (busy) return;
    setBusy(true);
    setError(null);
    ask({ call: "mail_send", args: { account: account.id, draft: draft() } }).then(
      (r) => {
        setBusy(false);
        onDone((r as MailSendReply).kept_copy ? "Sent. A copy is in Sent." : "Sent.");
      },
      (e: unknown) => {
        setBusy(false);
        setConfirm(false);
        setError(words(e));
      },
    );
  };
  const field = (label: string, key: "to" | "cc" | "subject", placeholder?: string) => (
    <label class="wrow">
      <span>{label}</span>
      <input
        type="text"
        name={key}
        value={w[key]}
        placeholder={placeholder}
        spellcheck={key === "subject"}
        onInput={(e) => setW({ ...w, [key]: (e.target as HTMLInputElement).value })}
      />
    </label>
  );
  const recipients = [...people(w.to), ...people(w.cc)];
  return (
    <section class="write" aria-labelledby="write-title">
      <div class="write-head">
        <h2 id="write-title">New mail</h2>
        <button type="button" class="quiet-btn" onClick={onDiscard}>
          Discard
        </button>
        <button type="button" class="go" data-pap-key="mail.send_ask" onClick={() => setConfirm(true)}>
          Send…
        </button>
      </div>
      <p class="wrow from-row">
        <span>From</span>
        <span dir="auto">
          {account.name} &lt;{account.address}&gt;
        </span>
      </p>
      {field("To", "to")}
      {field("Cc", "cc", "Add people")}
      {field("Subject", "subject")}
      <textarea
        class="compose"
        aria-label="Message"
        value={w.body}
        onInput={(e) => setW({ ...w, body: (e.target as HTMLTextAreaElement).value })}
      />
      <p class="quiet small">Plain text. Nothing is sent until you press Send and say yes.</p>
      {error !== null ? <Alert text={error} /> : null}
      {confirm ? (
        <div class="scrim">
          <div
            class="dialog"
            role="dialog"
            aria-modal="true"
            aria-labelledby="send-title"
            aria-describedby="send-what"
          >
            <p id="send-title" class="dialog-title">
              Send this mail?
            </p>
            <p id="send-what" class="quiet small">
              To {recipients.length > 0 ? recipients.join(", ") : "nobody yet"}
              <br />
              Subject: {w.subject || "(No subject)"}
              <br />
              From {account.address}, through {account.smtp_host}
            </p>
            <div class="actions">
              <button type="button" class="quiet-btn" onClick={() => setConfirm(false)}>
                Keep writing
              </button>
              <button type="button" class="go" ref={sendRef} data-pap-key="mail.send" aria-disabled={busy ? "true" : undefined} onClick={send}>
                Send
              </button>
            </div>
          </div>
        </div>
      ) : null}
    </section>
  );
}

// ---- the window

function MailApp() {
  const [accounts, setAccounts] = useState<MailAccount[] | null>(null);
  const [current, setCurrent] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [managing, setManaging] = useState(false);
  const [removing, setRemoving] = useState<string | null>(null);
  const [folders, setFolders] = useState<MailFolder[]>([]);
  const [folder, setFolder] = useState("INBOX");
  const [list, setList] = useState<MailListReply | null>(null);
  const [open, setOpen] = useState<MailMessage | null>(null);
  const [writing, setWriting] = useState<Writing | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [status, setStatus] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);

  const account = accounts?.find((a) => a.id === current) ?? accounts?.[0] ?? null;

  const loadAccounts = (): void => {
    ask({ call: "mail_accounts" }).then(
      (r) => setAccounts((r as MailAccountsReply).accounts),
      (e: unknown) => {
        setAccounts([]);
        setError(words(e));
      },
    );
  };
  useEffect(loadAccounts, []);
  // The assistant reads Mail's own tree (with its rights); it has no verbs
  // of Mail's in this slice, and pressing Send through it is a send that asks.
  useEffect(() => {
    startPap();
  }, []);

  const refresh = (id: string, f: string): void => {
    setLoading(true);
    setError(null);
    ask({ call: "mail_list", args: { account: id, folder: f } }).then(
      (r) => {
        setLoading(false);
        setList(r as MailListReply);
      },
      (e: unknown) => {
        setLoading(false);
        setList(null);
        setError(words(e));
      },
    );
  };

  useEffect(() => {
    if (!account) return;
    setFolders([]);
    setOpen(null);
    setList(null);
    setFolder("INBOX");
    setError(null);
    ask({ call: "mail_folders", args: { account: account.id } }).then(
      (r) => {
        const fs = (r as MailFoldersReply).folders;
        setFolders(fs);
        const inbox = fs.find((f) => f.role === "inbox")?.id ?? fs[0]?.id ?? "INBOX";
        setFolder(inbox);
        refresh(account.id, inbox);
      },
      (e: unknown) => setError(words(e)),
    );
  }, [account?.id]);

  const pick = (f: string): void => {
    if (!account) return;
    setFolder(f);
    setOpen(null);
    setWriting(null);
    refresh(account.id, f);
  };

  const read = (m: MailSummary): void => {
    if (!account) return;
    setWriting(null);
    setStatus(null);
    ask({ call: "mail_read", args: { account: account.id, folder, uid: m.uid } }).then(
      (r) => {
        setOpen(r as MailMessage);
        setList((l) => (l ? { ...l, messages: l.messages.map((x) => (x.uid === m.uid ? { ...x, seen: true } : x)) } : l));
      },
      (e: unknown) => setError(words(e)),
    );
  };

  const typeAgain = (): void => {
    if (!account) return;
    ask({ call: "mail_account_password", args: { account: account.id } }).then(
      (r) => {
        if ((r as MailAccountAddReply).account) {
          setError(null);
          refresh(account.id, folder);
        }
      },
      (e: unknown) => setError(words(e)),
    );
  };

  const remove = (id: string): void => {
    ask({ call: "mail_account_remove", args: { account: id } }).then(
      () => {
        setRemoving(null);
        setCurrent(null);
        loadAccounts();
      },
      (e: unknown) => setError(words(e)),
    );
  };

  if (accounts === null) {
    return (
      <main class="mail">
        <p class="note" role="status">
          <span>Opening…</span>
        </p>
      </main>
    );
  }
  if (accounts.length === 0 || adding || !account) {
    return (
      <AddAccount
        first={accounts.length === 0}
        onAdded={(a) => {
          setAdding(false);
          setCurrent(a.id);
          loadAccounts();
        }}
        onCancel={accounts.length > 0 ? () => setAdding(false) : undefined}
      />
    );
  }

  const unseen = list?.messages.filter((m) => !m.seen).length ?? 0;
  const folderName = folders.find((f) => f.id === folder)?.name ?? "Inbox";

  return (
    <main class="mail">
      <nav class="side" aria-label="Folders">
        <div class="me">
          <p class="me-name" dir="auto">
            {account.name}
          </p>
          <p class="quiet small">{account.address}</p>
        </div>
        <div class="write-btn">
          <button
            type="button"
            class="go"
            data-pap-key="mail.write"
            onClick={() => {
              setStatus(null);
              setWriting({ to: "", cc: "", subject: "", body: "", inReplyTo: null });
            }}
          >
            Write
          </button>
        </div>
        <ul class="folders">
          {folders.map((f) => (
            <li key={f.id}>
              <button
                type="button"
                data-pap-key={`mail.folder.${f.role === "other" ? f.id : f.role}`}
                aria-current={f.id === folder ? "true" : undefined}
                onClick={() => pick(f.id)}
              >
                <span dir="auto">{f.name}</span>
                {f.id === folder && unseen > 0 ? <span class="count">{unseen}</span> : null}
              </button>
            </li>
          ))}
        </ul>
        <div class="side-foot">
          <button type="button" class="quiet-btn" aria-expanded={managing} onClick={() => setManaging(!managing)}>
            Accounts
          </button>
        </div>
      </nav>
      {managing ? (
        <section class="accounts" aria-labelledby="accounts-title">
          <h2 id="accounts-title">Accounts</h2>
          <ul>
            {accounts.map((a) => (
              <li key={a.id} class="account-row">
                <button
                  type="button"
                  class="account-pick"
                  aria-current={a.id === account.id ? "true" : undefined}
                  onClick={() => {
                    setCurrent(a.id);
                    setManaging(false);
                  }}
                >
                  <span dir="auto">{a.name}</span>
                  <span class="quiet small">{a.address}</span>
                </button>
                {removing === a.id ? (
                  <div class="confirm-remove" role="group" aria-label={`Remove ${a.address}?`}>
                    <p class="quiet small">
                      Mail forgets {a.address} and deletes its app password from the keyring. The mail stays on the server.
                    </p>
                    <button type="button" class="quiet-btn" onClick={() => setRemoving(null)}>
                      Keep it
                    </button>
                    <button type="button" class="quiet-btn danger" onClick={() => remove(a.id)}>
                      Remove
                    </button>
                  </div>
                ) : (
                  <button type="button" class="quiet-btn" aria-label={`Remove ${a.address}…`} onClick={() => setRemoving(a.id)}>
                    Remove…
                  </button>
                )}
              </li>
            ))}
          </ul>
          <button type="button" class="quiet-btn blue" onClick={() => setAdding(true)}>
            Add another account
          </button>
        </section>
      ) : writing !== null ? (
        <Write
          account={account}
          start={writing}
          onDiscard={() => setWriting(null)}
          onDone={(w) => {
            setWriting(null);
            setStatus(w);
          }}
        />
      ) : (
        <>
          <section class="list" aria-labelledby="list-title">
            <div class="list-head">
              <h2 id="list-title" dir="auto">
                {folderName}
              </h2>
              {unseen > 0 ? <span class="quiet small">{unseen} new</span> : null}
              <button type="button" class="quiet-btn" data-pap-key="mail.check" onClick={() => refresh(account.id, folder)}>
                Check now
              </button>
            </div>
            {error !== null ? (
              <Alert text={error}>
                {error.includes(SIGN_IN) ? (
                  <button type="button" class="go" onClick={typeAgain}>
                    Type the app password again…
                  </button>
                ) : null}
              </Alert>
            ) : null}
            {status !== null ? (
              <p class="note" role="status">
                <span>{status}</span>
              </p>
            ) : null}
            {loading && list === null ? (
              <p class="note" role="status">
                <span>Looking…</span>
              </p>
            ) : null}
            {list !== null && list.messages.length === 0 ? <p class="note">No mail here.</p> : null}
            <ul class="mails">
              {(list?.messages ?? []).map((m) => (
                <li key={m.uid}>
                  <button
                    type="button"
                    class={m.seen ? "mail-row" : "mail-row unseen"}
                    data-pap-key={`mail.row.${m.uid}`}
                    aria-current={open?.uid === m.uid ? "true" : undefined}
                    aria-label={`${m.seen ? "" : "New. "}${m.from}: ${m.subject || "(No subject)"}, ${when(m.date)}`}
                    onClick={() => read(m)}
                  >
                    <span class="mail-top">
                      <span class="mail-from" dir="auto">
                        {m.from || m.from_address}
                      </span>
                      <span class="quiet small">{when(m.date)}</span>
                    </span>
                    <span class="mail-subject" dir="auto">
                      {m.subject || "(No subject)"}
                    </span>
                  </button>
                </li>
              ))}
            </ul>
          </section>
          {open !== null ? (
            <Reader
              account={account}
              message={open}
              onReply={(m) =>
                setWriting({
                  to: m.from_address,
                  cc: "",
                  subject: reSubject(m.subject),
                  body: "",
                  inReplyTo: m.message_id,
                })
              }
            />
          ) : (
            <div class="reader empty" aria-hidden="true" />
          )}
        </>
      )}
    </main>
  );
}

startApp(() => <MailApp />, { look: "light" });
