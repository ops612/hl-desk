// Languages for voice to text. Codes as the model takes them; Rust checks against the same list
// (src-tauri/src/voice/text.rs LANGUAGES). "auto": the model detects the language.

/** The ones used here every day come first. */
export const MAIN: [string, string][] = [
  ["auto", "Detect automatically"],
  ["yue", "Cantonese"],
  ["zh", "Mandarin"],
  ["en", "English"],
];

/** The rest, A to Z. */
export const MORE: [string, string][] = [
  ["ar", "Arabic"], ["cs", "Czech"], ["da", "Danish"], ["nl", "Dutch"], ["fil", "Filipino"], ["fi", "Finnish"],
  ["fr", "French"], ["de", "German"], ["el", "Greek"], ["hi", "Hindi"], ["hu", "Hungarian"], ["id", "Indonesian"],
  ["it", "Italian"], ["ja", "Japanese"], ["ko", "Korean"], ["mk", "Macedonian"], ["ms", "Malay"], ["fa", "Persian"],
  ["pl", "Polish"], ["pt", "Portuguese"], ["ro", "Romanian"], ["ru", "Russian"], ["es", "Spanish"], ["sv", "Swedish"],
  ["th", "Thai"], ["tr", "Turkish"], ["vi", "Vietnamese"],
];

/** "Cantonese" for "yue"; "Any language" for "auto". */
export function languageName(code: string): string {
  if (code === "auto") return "Any language";
  return [...MAIN, ...MORE].find(([c]) => c === code)?.[1] ?? code;
}
