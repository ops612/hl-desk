// Sign PDF: where a placed item lands in the PDF, and the stamping itself (pdf-lib). Tested in
// stamp.test.ts. A placement is kept in fractions of the page as it is shown (rotation applied),
// so it stays put at any zoom; on save it becomes PDF points on the page's crop box.
import {
  PDFContentStream,
  PDFDocument,
  degrees,
  popGraphicsState,
  pushGraphicsState,
  type PDFImage,
  type PDFPage,
} from "pdf-lib";

/** A saved item placed on a page: fractions (0 to 1) of the shown page, top-left origin. */
export type Placement = {
  id: number;
  page: number; // 0-based
  fx: number;
  fy: number;
  fw: number;
  fh: number;
  /** Turn clockwise as shown, in degrees, about the box's centre (0 or missing: upright). */
  angle?: number;
  /** The picture drawn there (PNG data URL): a signature, a chop, or text and dates drawn as a picture. */
  png: string;
};

/** The box the page is shown in (PDF crop box) and the page's rotation (0, 90, 180 or 270). */
export type PageBox = { x: number; y: number; width: number; height: number; rotation: number };

/** 0, 90, 180 or 270 for any multiple of 90 (negative ones too). */
export function normalRotation(angle: number): number {
  return (((Math.round(angle / 90) * 90) % 360) + 360) % 360;
}

/** The page's size as shown: width and height swap for 90 and 270. */
export function shownSize(box: PageBox): { width: number; height: number } {
  const r = normalRotation(box.rotation);
  return r === 90 || r === 270 ? { width: box.height, height: box.width } : { width: box.width, height: box.height };
}

/** A point on the shown page (points from its top-left, y down) in PDF user space. */
export function toPdfPoint(box: PageBox, u: number, v: number): [number, number] {
  const { x: X, y: Y, width: W, height: H } = box;
  switch (normalRotation(box.rotation)) {
    case 90:
      return [X + v, Y + u];
    case 180:
      return [X + W - u, Y + v];
    case 270:
      return [X + W - v, Y + H - u];
    default:
      return [X + u, Y + H - v];
  }
}

/**
 * What pdf-lib's drawImage needs so the picture looks as shown on the page: the PDF point of the
 * picture's own bottom-left corner, its size in points, and the turn (anticlockwise) that undoes
 * the page's rotation and adds the item's own clockwise angle.
 */
export function imageSpot(
  box: PageBox,
  p: Pick<Placement, "fx" | "fy" | "fw" | "fh" | "angle">,
): { x: number; y: number; width: number; height: number; rotate: number } {
  const shown = shownSize(box);
  const width = p.fw * shown.width;
  const height = p.fh * shown.height;
  const angle = p.angle ?? 0;
  const a = (angle * Math.PI) / 180;
  // The bottom-left corner, offset (-w/2, +h/2) from the centre, turned clockwise (v points down).
  const cu = p.fx * shown.width + width / 2;
  const cv = p.fy * shown.height + height / 2;
  const u = cu - (width / 2) * Math.cos(a) - (height / 2) * Math.sin(a);
  const v = cv - (width / 2) * Math.sin(a) + (height / 2) * Math.cos(a);
  const [x, y] = toPdfPoint(box, u, v);
  return { x, y, width, height, rotate: normalRotation(box.rotation) - angle };
}

/** The page's crop box and rotation as pdf.js shows it. */
export function pageBox(page: PDFPage): PageBox {
  const crop = page.getCropBox();
  return { x: crop.x, y: crop.y, width: crop.width, height: crop.height, rotation: page.getRotation().angle };
}

/** The bytes of a PNG data URL. */
export function dataUrlBytes(url: string): Uint8Array {
  const base64 = url.slice(url.indexOf(",") + 1);
  const bin = atob(base64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

/**
 * Wraps the page's own drawing in save/restore, once, so a page that leaves its drawing state
 * changed (scaled, moved) cannot shift what is drawn after it.
 */
function isolate(doc: PDFDocument, page: PDFPage): void {
  page.node.normalize();
  const ctx = doc.context;
  const start = ctx.register(PDFContentStream.of(ctx.obj({}), [pushGraphicsState()]));
  const end = ctx.register(PDFContentStream.of(ctx.obj({}), [popGraphicsState()]));
  page.node.wrapContentStreams(start, end);
}

/** Thrown for a PDF with a password or other encryption (pdf-lib cannot write those safely). */
export class EncryptedError extends Error {}

/**
 * The PDF with every placement drawn on its page as a picture. Text, pictures and form fields
 * already in the PDF are kept as they are.
 */
export async function stampPdf(original: Uint8Array, placements: Placement[]): Promise<Uint8Array> {
  let doc: PDFDocument;
  try {
    doc = await PDFDocument.load(original, { updateMetadata: false });
  } catch (e) {
    if (String(e).includes("encrypted")) throw new EncryptedError("password-protected");
    throw e;
  }
  const pages = doc.getPages();
  const images = new Map<string, PDFImage>();
  const isolated = new Set<number>();
  for (const p of placements) {
    const page = pages[p.page];
    if (!page) continue;
    let image = images.get(p.png);
    if (!image) {
      image = await doc.embedPng(dataUrlBytes(p.png));
      images.set(p.png, image);
    }
    if (!isolated.has(p.page)) {
      isolate(doc, page);
      isolated.add(p.page);
    }
    const spot = imageSpot(pageBox(page), p);
    page.drawImage(image, { ...spot, rotate: degrees(spot.rotate) });
  }
  return doc.save({ useObjectStreams: false });
}
