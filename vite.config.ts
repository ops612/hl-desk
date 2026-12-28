import { cpSync, createReadStream, existsSync, statSync } from "node:fs";
import { join, normalize } from "node:path";
import { defineConfig, type Plugin } from "vite";

// pdf.js data for the Sign PDF window (src/sign/main.ts): character maps (Chinese and other
// CJK fonts), standard fonts, ICC profiles and its wasm decoders, served at /pdfjs/ from the
// installed pdfjs-dist (so they always match its version) and copied into dist/pdfjs on build.
const PDFJS_DIRS = ["cmaps", "standard_fonts", "iccs", "wasm"];
const pdfjsRoot = join("node_modules", "pdfjs-dist");
function pdfjsAssets(): Plugin {
  return {
    name: "hl-pdfjs-assets",
    configureServer(server) {
      server.middlewares.use("/pdfjs", (req, res, next) => {
        const rel = normalize(decodeURIComponent((req.url ?? "").split("?")[0])).replace(/^[\\/]+/, "");
        const file = join(pdfjsRoot, rel);
        if (!PDFJS_DIRS.includes(rel.split(/[\\/]/)[0]) || !existsSync(file) || !statSync(file).isFile()) return next();
        if (file.endsWith(".wasm")) res.setHeader("Content-Type", "application/wasm");
        createReadStream(file).pipe(res);
      });
    },
    closeBundle() {
      for (const dir of PDFJS_DIRS) cpSync(join(pdfjsRoot, dir), join("dist", "pdfjs", dir), { recursive: true });
    },
  };
}

// Tauri expects a fixed port and the built files in ../dist (see src-tauri/tauri.conf.json).
// The pages: the popover (index.html), the screenshot editor window (editor.html), the
// Windows area-capture overlay (overlay.html), the corner toast (toast.html), the translate
// card (translate.html), the Translate window (translator.html), Compress (compress.html),
// Sign PDF (sign.html) and the speak-to-type bar (speak.html). public/translate/ (the Bergamot engine) is copied as is.
export default defineConfig({
  clearScreen: false,
  plugins: [pdfjsAssets()],
  // The pdf.js worker (src/sign/pdf-worker.ts) is an ES module.
  worker: { format: "es" },
  server: { port: 1420, strictPort: true },
  envPrefix: ["VITE_", "TAURI_ENV_"],
  build: {
    target: ["es2021", "safari15", "chrome105"],
    outDir: "dist",
    rolldownOptions: {
      input: { main: "index.html", editor: "editor.html", overlay: "overlay.html", toast: "toast.html", translate: "translate.html", translator: "translator.html", compress: "compress.html", sign: "sign.html", speak: "speak.html" },
    },
  },
});
