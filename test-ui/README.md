# The window in a browser, with a pretend back end

`npx vite --port 1532`, then `node test-ui/sync.mjs [folder for pictures]`. It drives Chrome with real clicks and
keys (`page.mjs`), and `mock.js` answers instead of Rust.
