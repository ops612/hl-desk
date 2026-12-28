// Prompts: names, tags, search, filter and order (no page access, tested in logic.test.ts).

export interface Prompt {
  id: number;
  name: string;
  body: string;
  tags: string[];
  pinned: boolean;
  updatedAt: number;
}

/** Longest tag, in characters. */
export const TAG_MAX = 30;

const fold = (s: string) => s.toLocaleLowerCase();
const same = (a: string, b: string) => fold(a) === fold(b);
const has = (tags: string[], tag: string) => tags.some((t) => same(t, tag));
const oneLine = (s: string) => s.replace(/\s+/g, " ").trim();

/** "  #Email  reply " is "Email reply". */
export function cleanTag(raw: string): string {
  return Array.from(oneLine(raw.replace(/^[\s#＃]+/, ""))).slice(0, TAG_MAX).join("").trim();
}

/** Adds what was typed (one tag, or several with commas between them). A tag already used on
 *  another prompt keeps that spelling, so "Email" and "email" stay one tag. */
export function addTags(tags: string[], typed: string, known: string[]): string[] {
  const next = [...tags];
  for (const part of typed.split(/[,，、\n]/)) {
    const tag = cleanTag(part);
    if (tag && !has(next, tag)) next.push(known.find((k) => same(k, tag)) ?? tag);
  }
  return next;
}

/** Every tag in use, the most used first, then by name. */
export function allTags(prompts: Prompt[]): string[] {
  const count = new Map<string, number>();
  for (const p of prompts) for (const t of p.tags) count.set(t, (count.get(t) ?? 0) + 1);
  return [...count.keys()].sort((a, b) => count.get(b)! - count.get(a)! || a.localeCompare(b, undefined, { numeric: true }));
}

const hasAll = (p: Prompt, tags: string[]) => tags.every((t) => has(p.tags, t));

/** The tags to offer as filters: all of them, or with some chosen only those that still leave a
 *  prompt to show (so a click never empties the list). */
export function filterTags(prompts: Prompt[], chosen: string[]): string[] {
  const left = allTags(prompts.filter((p) => hasAll(p, chosen)));
  return allTags(prompts).filter((t) => has(chosen, t) || has(left, t));
}

/** The prompts with every chosen tag and every searched word (in the name, text or tags):
 *  pinned first, then the newest edit. */
export function visible(prompts: Prompt[], query: string, chosen: string[]): Prompt[] {
  const words = fold(query).split(/\s+/).filter(Boolean);
  return prompts
    .filter((p) => {
      if (!hasAll(p, chosen)) return false;
      const text = fold([p.name, p.body, ...p.tags].join("\n"));
      return words.every((w) => text.includes(w));
    })
    .sort((a, b) => Number(b.pinned) - Number(a.pinned) || b.updatedAt - a.updatedAt || b.id - a.id);
}

/** Tags to suggest while one is typed: used on other prompts, not on this one yet. */
export function suggest(known: string[], tags: string[], typed: string): string[] {
  const q = fold(cleanTag(typed));
  return known.filter((t) => !has(tags, t) && fold(t).includes(q));
}

/** A row's title and the line under it. Without a name the first line of the text is the title. */
export function rowText(p: Prompt): { title: string; preview: string } {
  const body = oneLine(p.body.slice(0, 600));
  if (p.name.trim()) return { title: oneLine(p.name), preview: body || "No text yet" };
  const [first, ...rest] = p.body.trim().slice(0, 600).split("\n");
  return { title: oneLine(first), preview: oneLine(rest.join(" ")) };
}

/** Nothing worth keeping: no name and no text. */
export const isBlank = (p: Pick<Prompt, "name" | "body">) => !p.name.trim() && !p.body.trim();
