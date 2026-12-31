// The service on this computer with a pretend staff sign-in, for tests of the app itself:
//   node sync/test/serve.mjs   (prints one line of JSON: {url, control})
// The control address: POST /browser {url} plays the person in the browser and answers {go}, the
// 127.0.0.1 address it ends at; POST /person {sub, email} changes who signs in.
import { createServer } from 'node:http';
import { world } from './world.js';

const w = await world();
const control = createServer((req, res) => {
  let text = '';
  req.on('data', (d) => (text += d));
  req.on('end', async () => {
    const send = (v) => { res.writeHead(200, { 'content-type': 'application/json' }); res.end(JSON.stringify(v)); };
    try {
      const b = JSON.parse(text || '{}');
      if (req.url === '/browser') return send({ go: String((await w.browser(b.url)).go) });
      if (req.url === '/person') { w.person = b; return send({}); }
      send({ error: 'unknown' });
    } catch (e) {
      send({ error: String(e) });
    }
  });
});
control.listen(0, '127.0.0.1', () => console.log(JSON.stringify({ url: w.url, control: `http://127.0.0.1:${control.address().port}` })));
for (const s of ['SIGINT', 'SIGTERM']) process.on(s, () => { w.stop(); process.exit(0); });
