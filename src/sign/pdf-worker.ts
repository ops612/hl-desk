// The pdf.js worker for the Sign PDF window, with the polyfills older WebKit needs loaded first
// (polyfill.ts). Built by Vite as a module worker (main.ts: import "./pdf-worker?worker").
import "./polyfill";
import "pdfjs-dist/legacy/build/pdf.worker.mjs";
