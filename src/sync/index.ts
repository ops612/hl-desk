// Sync (docs/sync-plan.md): the part in Settings, and the card with which another computer asks to
// be let in. Rust does the work and sends a new status ("sync://status"); this only draws it.
// Hidden when HL Desk was built without the sync service.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { icon } from "../icons";
import { computerText, helpers, noticeText, spaced, stateText, type Computer, type SyncStatus } from "./status";
import "./sync.css";

type Kind = "clip" | "note" | "prompt";
const KINDS: [Kind, string, string][] = [
  ["clip", "Clipboard", "Text and images, for as long as Keep says"],
  ["note", "Notes", ""],
  ["prompt", "Prompts", ""],
];

function run(ask: { do: string; [k: string]: unknown }): void {
  invoke("sync_do", { ask }).catch((e) => {
    invoke("app_log", { level: "error", message: `sync page: ${e}` }).catch(() => {});
  });
}

function make<K extends keyof HTMLElementTagNameMap>(tag: K, cls = "", text = ""): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  e.textContent = text;
  return e;
}

function button(label: string, cls: string, click: () => void): HTMLButtonElement {
  const b = make("button", cls, label);
  b.type = "button";
  b.addEventListener("click", click);
  return b;
}

/** `settings`: the section in the Settings sheet; `card`: the bar under the header. */
export function mountSync(settings: HTMLElement, card: HTMLElement): void {
  settings.hidden = true;
  let status: SyncStatus | null = null;
  /** A second click is needed for these: "again", or the id of a computer to remove. */
  let sure = "";
  /** "Later" on the sign-in card: until HL Desk starts again. */
  let later = false;

  function draw(s: SyncStatus): void {
    if (status && status.phase !== s.phase) sure = "";
    status = s;
    settings.hidden = false;
    const typed = card.querySelector<HTMLInputElement>("input")?.value ?? "";
    drawCard(s, typed);
    const focused = settings.contains(document.activeElement) ? (document.activeElement as HTMLElement).dataset.key : undefined;
    const head = make("h3", "sheet-section");
    head.innerHTML = `${icon("sync")}Sync`;
    if (s.phase === "on") {
      const st = stateText(s);
      head.append(make("span", `sc-hint${st.bad ? " sync-bad" : ""}`, st.text));
    }
    settings.replaceChildren(head, ...notice(s), ...(s.phase === "on" ? on(s) : [step(s)]));
    if (focused) settings.querySelector<HTMLElement>(`[data-key="${CSS.escape(focused)}"]`)?.focus();
  }

  const again = () => status && draw(status);

  function notice(s: SyncStatus): HTMLElement[] {
    if (!s.notice) return [];
    const { text, bad } = noticeText(s.notice);
    const p = make("p", bad ? "setting-error" : "hint", text);
    p.setAttribute("role", "status");
    return [p];
  }

  // ---- signing in and getting in ----

  function box(title: string, text: string | Node, ...rest: Node[]): HTMLElement {
    const b = make("div", "sync-box");
    const p = make("p", "sync-text");
    p.append(text);
    b.append(make("strong", "", title), p, ...rest);
    return b;
  }

  function actions(...b: HTMLElement[]): HTMLElement {
    const a = make("div", "sync-actions");
    a.append(...b);
    return a;
  }

  const cancel = () => button("Cancel", "btn", () => run({ do: "cancel-ask" }));

  /** Start again empties the service for every computer, so it takes two clicks. */
  function startAgain(s: SyncStatus): HTMLElement {
    const p = make("p", "hint");
    if (s.notice?.code === "sign-in-fresh") {
      p.append(button("Sign in again", "link-btn", () => run({ do: "sign-in" })));
    } else if (sure === "again") {
      p.append(
        "Your other computers stop syncing. What is on them stays there. ",
        button("Start again", "link-btn", () => { sure = ""; run({ do: "again" }); }),
        " · ",
        button("No", "link-btn", () => { sure = ""; again(); }),
      );
    } else {
      p.append("Don't have the other computer any more? ", button("Start again from this one", "link-btn", () => { sure = "again"; again(); }));
    }
    return p;
  }

  function step(s: SyncStatus): HTMLElement {
    switch (s.phase) {
      case "signing-in":
        return box("Sign in in your browser", "Your browser opened the Hobbyland sign-in. Come back here when it says you are signed in.",
          actions(button("Cancel", "btn", () => run({ do: "cancel-sign-in" }))));
      case "first":
        return box("Is this your first computer with sync?", `No other computer is signed in as ${s.email}. If you already sync on another one, click Cancel.`,
          actions(cancel(), button("Yes, start here", "btn-primary", () => run({ do: "first" }))));
      case "alone":
        return box("Your other computers are signed out", "Sign in on one of them, then ask again here. Or start again from this one.",
          actions(cancel(), button("Ask again", "btn", () => run({ do: "ask" }))), startAgain(s));
      case "waiting": {
        const asked = s.notice?.code !== "not-let-in";
        return box("One more step", asked ? `On ${helpers(s)}, open HL Desk and click Continue.` : "Ask again when you are at your other computer.",
          actions(cancel(), ...(asked ? [] : [button("Ask again", "btn-primary", () => run({ do: "ask" }))])), startAgain(s));
      }
      case "number": {
        const n = make("div", "sync-number", spaced(s.number));
        n.setAttribute("aria-label", s.number.split("").join(" "));
        return box(`Type this number on ${s.helper}`, n, actions(cancel()));
      }
      case "confirm":
        return box(`Does ${s.helper} say "connected"?`, "Click Yes only if you see it there yourself.",
          actions(button("No", "btn", () => run({ do: "cancel-ask" })), button("Yes", "btn-primary", () => run({ do: "connected" }))));
      default:
        return box("The same HL Desk on all your computers", "Copy on one computer, use it on the other. Your notes and prompts come along too.",
          actions(button("Sign in with Hobbyland", "btn-primary", () => run({ do: "sign-in" }))),
          make("p", "hint", "Off until you sign in. Everything is locked before it leaves this computer. Only your own computers can open it."));
    }
  }

  // ---- on ----

  function on(s: SyncStatus): HTMLElement[] {
    const account = make("div", "setting");
    const who = make("span", "setting-label", "Signed in");
    who.append(make("span", "hint", s.email));
    account.append(who, s.signInAgain
      ? button("Sign in again", "btn-primary", () => run({ do: "sign-in" }))
      : button("Sign out", "btn", () => run({ do: "sign-out" })));
    const kinds = KINDS.map(([kind, name, hint]) => {
      const row = make("label", "setting");
      const label = make("span", "setting-label", name);
      if (hint) label.append(make("span", "hint", hint));
      const sw = make("input", "switch");
      sw.type = "checkbox";
      sw.setAttribute("role", "switch");
      sw.setAttribute("aria-label", `Sync ${name}`);
      sw.dataset.key = kind;
      sw.checked = s.kinds[kind];
      sw.addEventListener("change", () => run({ do: "set-kind", kind, on: sw.checked }));
      row.append(label, sw);
      return row;
    });
    const head = make("h3", "sheet-section");
    head.innerHTML = `${icon("laptop")}Your computers`;
    return [account, ...kinds, head, ...s.computers.map(computer),
      make("p", "hint sync-not", "Not synced: copied files, screenshots you did not copy, and anything a password manager marks as private.")];
  }

  function computer(c: Computer): HTMLElement {
    const row = make("div", "setting");
    const name = make("span", "setting-label", c.name);
    name.append(make("span", "hint", sure === c.id ? "It stops syncing. What is on it stays there." : computerText(c)));
    row.append(name);
    if (c.this) return row;
    if (sure === c.id) {
      const two = make("span", "sync-actions");
      two.append(button("No", "btn", () => { sure = ""; again(); }), button("Remove", "btn sync-red", () => { sure = ""; run({ do: "remove", computer: c.id }); }));
      row.append(two);
    } else {
      const b = button("Remove", "btn", () => { sure = c.id; again(); });
      b.setAttribute("aria-label", `Remove ${c.name}`);
      row.append(b);
    }
    return row;
  }

  // ---- another computer asks ----

  function drawCard(s: SyncStatus, typed: string): void {
    const a = s.asking;
    // Sync stopped: said here too, since nobody looks in Settings for it.
    if (!a && s.signInAgain && !later) {
      card.hidden = false;
      const lines = make("p", "update-notes sync-lines", "A sign-in for sync lasts 30 days. What is on this computer stays here.");
      const r = make("div", "update-actions");
      r.append(button("Later", "btn", () => { later = true; again(); }), button("Sign in again", "btn-primary", () => run({ do: "sign-in" })));
      card.replaceChildren(make("p", "update-title sync-title", "Sign in again to go on syncing"), lines, r);
      return;
    }
    const done = !a && s.notice && ["connected", "wrong-number", "too-many-tries", "other-removed", "other-added", "others-changed", "removed", "signed-out"].includes(s.notice.code) ? s.notice : null;
    card.hidden = !a && !done;
    if (card.hidden) return;
    const title = (text: string) => make("p", "update-title sync-title", text);
    const text = (t: string, cls = "update-notes sync-lines") => make("p", cls, t);
    const row = (...b: HTMLElement[]) => {
      const r = make("div", "update-actions");
      r.append(...b);
      return r;
    };
    if (done) {
      const n = noticeText(done);
      card.replaceChildren(text(n.text, n.bad ? "setting-error" : "update-title sync-title"), row(button("OK", "btn", () => run({ do: "seen-notice" }))));
      return;
    }
    if (!a) return;
    const no = button(a.step === "asked" ? "Not me" : "Cancel", "btn", () => run({ do: "not-me", computer: a.computer }));
    if (a.step === "asked") {
      card.replaceChildren(title(`${a.name} wants to sync with you`), text("Continue only if it is your computer and you are signing in on it now."),
        row(no, button("Continue", "btn-primary", () => run({ do: "continue", computer: a.computer }))));
      return;
    }
    if (a.step === "busy") {
      card.replaceChildren(title(`Connecting to ${a.name}…`), row(no));
      return;
    }
    const had = card.querySelector<HTMLInputElement>("input");
    const input = make("input", "field sync-field");
    input.type = "text";
    input.inputMode = "numeric";
    input.autocomplete = "off";
    input.maxLength = 7;
    input.placeholder = "000 000";
    input.setAttribute("aria-label", `The number ${a.name} shows`);
    // A new status while typing must not take the digits away; a wrong number goes.
    input.value = a.step === "wrong" && wrongShown !== a.computer ? "" : typed;
    const go = button("Connect", "btn-primary", () => {
      const number = input.value.replace(/\D/g, "");
      if (number.length !== 6) return input.focus();
      wrongShown = "";
      run({ do: "number", computer: a.computer, number });
    });
    input.addEventListener("keydown", (e) => {
      if (e.key === "Enter") {
        e.preventDefault();
        go.click();
      }
    });
    const line = make("div", "sync-type");
    line.append(input, no, go);
    card.replaceChildren(title(`Type the number that ${a.name} shows`), ...(a.step === "wrong" ? [text("That is not the number. Look again.", "setting-error")] : []), line);
    if (a.step === "wrong") wrongShown = a.computer;
    if (!had || had === document.activeElement || document.activeElement === document.body) input.focus();
  }
  let wrongShown = "";

  void listen<SyncStatus>("sync://status", (e) => draw(e.payload));
  const load = () =>
    invoke<SyncStatus | null>("sync_status")
      .then((s) => {
        if (s) draw(s);
      })
      .catch(() => {});
  void load();
  window.addEventListener("focus", () => {
    if (status && status.phase !== "off") run({ do: "look" });
  });
  // "2 minutes ago" moves on.
  setInterval(() => {
    if (status?.phase === "on" && !document.hidden && !sure) draw(status);
  }, 60_000);
}
