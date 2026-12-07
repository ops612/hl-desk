// npm test (node --test; Node 22.18+ runs TypeScript directly). Not part of tsc (tsconfig exclude).
import assert from "node:assert/strict";
import { test } from "node:test";
import { PDFDocument, PDFName, PDFDict, PDFRawStream, decodePDFRawStream, degrees } from "pdf-lib";
import { EncryptedError, imageSpot, normalRotation, shownSize, stampPdf, toPdfPoint, type PageBox } from "./stamp.ts";

// A 2 x 1 PNG (one red, one transparent pixel).
const PNG =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAAEUlEQVR4nGP4z8DwH4QZYAwAR8oH+Ywm+9wAAAAASUVORK5CYII=";

const A4: PageBox = { x: 0, y: 0, width: 595, height: 842, rotation: 0 };

test("normalRotation folds any multiple of 90 into 0-270", () => {
  assert.equal(normalRotation(0), 0);
  assert.equal(normalRotation(450), 90);
  assert.equal(normalRotation(-90), 270);
  assert.equal(normalRotation(180), 180);
});

test("shownSize swaps width and height for a turned page", () => {
  assert.deepEqual(shownSize(A4), { width: 595, height: 842 });
  assert.deepEqual(shownSize({ ...A4, rotation: 90 }), { width: 842, height: 595 });
});

test("toPdfPoint: the shown top-left corner is the right PDF corner for every rotation", () => {
  const box = { x: 10, y: 20, width: 100, height: 200, rotation: 0 };
  // Upright: top-left of the page is (x, y + height).
  assert.deepEqual(toPdfPoint(box, 0, 0), [10, 220]);
  // Turned clockwise: the page's bottom-left is shown top-left.
  assert.deepEqual(toPdfPoint({ ...box, rotation: 90 }, 0, 0), [10, 20]);
  assert.deepEqual(toPdfPoint({ ...box, rotation: 180 }, 0, 0), [110, 20]);
  assert.deepEqual(toPdfPoint({ ...box, rotation: 270 }, 0, 0), [110, 220]);
  // And the shown bottom-right is the opposite corner.
  assert.deepEqual(toPdfPoint(box, 100, 200), [110, 20]);
  assert.deepEqual(toPdfPoint({ ...box, rotation: 90 }, 200, 100), [110, 220]);
});

test("imageSpot on an upright page: bottom-left corner, size in points, no turn", () => {
  const spot = imageSpot(A4, { fx: 0.5, fy: 0.25, fw: 0.2, fh: 0.05 });
  assert.equal(spot.rotate, 0);
  assert.equal(spot.width, 119);
  assert.equal(spot.height, 42.1);
  assert.equal(spot.x, 297.5);
  // Top at 0.25 of 842 from the top; bottom-left is one height lower.
  assert.ok(Math.abs(spot.y - (842 - 0.25 * 842 - 42.1)) < 1e-9);
});

test("imageSpot on a page turned 90: the picture turns back with it", () => {
  const box = { ...A4, rotation: 90 }; // shown 842 wide, 595 high
  const spot = imageSpot(box, { fx: 0, fy: 0, fw: 0.1, fh: 0.1 });
  assert.equal(spot.rotate, 90);
  assert.ok(Math.abs(spot.width - 84.2) < 1e-9);
  assert.ok(Math.abs(spot.height - 59.5) < 1e-9);
  // Shown bottom-left (0, 59.5) is PDF (59.5, 0).
  assert.ok(Math.abs(spot.x - 59.5) < 1e-9);
  assert.equal(spot.y, 0);
});

/** All content stream text of page 0. */
function pageContent(doc: PDFDocument): string {
  const contents = doc.getPages()[0].node.Contents();
  const refs = contents && "asArray" in contents ? contents.asArray() : [contents];
  return refs
    .map((r) => {
      const s = doc.context.lookup(r!);
      return s instanceof PDFRawStream ? new TextDecoder().decode(decodePDFRawStream(s).decode()) : String(s);
    })
    .join("\n");
}

test("stampPdf draws the picture on the right page and keeps the page's own drawing", async () => {
  const src = await PDFDocument.create();
  src.addPage([595, 842]).drawText("Page one");
  src.addPage([595, 842]).drawText("Page two");
  const before = await src.save();

  const out = await stampPdf(before, [{ id: 1, page: 1, fx: 0.5, fy: 0.25, fw: 0.2, fh: 0.05, png: PNG }]);
  const doc = await PDFDocument.load(out);
  assert.equal(doc.getPageCount(), 2);
  const xobjects = (page: number) =>
    (doc.getPages()[page].node.Resources()?.lookupMaybe(PDFName.of("XObject"), PDFDict)?.keys().length ?? 0);
  assert.equal(xobjects(0), 0);
  assert.equal(xobjects(1), 1);
  const second = doc.getPages()[1].node.Contents();
  assert.ok(second && "asArray" in second && second.asArray().length >= 3, "wrapped in q ... Q, then the stamp");
  assert.equal(pageContent(doc).includes("Do"), false, "page one untouched");
});

test("stampPdf on a turned page draws the picture turned back", async () => {
  const src = await PDFDocument.create();
  src.addPage([595, 842]).setRotation(degrees(90));
  const out = await stampPdf(await src.save(), [{ id: 1, page: 0, fx: 0, fy: 0, fw: 0.1, fh: 0.1, png: PNG }]);
  const text = pageContent(await PDFDocument.load(out));
  // cos 90 = 0 (pdf-lib writes 6e-17), sin 90 = 1: a quarter turn after moving to (59.5, 0).
  assert.match(text, /1 0 0 1 59\.5 0 cm/);
  assert.match(text, /0(\.0+\d*)? 1 -1 0(\.0+\d*)? 0 0 cm/);
});

test("stampPdf refuses a password-protected PDF with EncryptedError", async () => {
  const src = await PDFDocument.create();
  src.addPage();
  const bytes = await src.save({ useObjectStreams: false });
  // Mark the trailer encrypted (pdf-lib only checks the Encrypt entry).
  const text = new TextDecoder("latin1").decode(bytes).replace("trailer\n<<", "trailer\n<<\n/Encrypt 1 0 R");
  const encrypted = Uint8Array.from(text, (c) => c.charCodeAt(0));
  await assert.rejects(stampPdf(encrypted, []), EncryptedError);
});
