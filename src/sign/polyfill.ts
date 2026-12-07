// What pdf.js (pdfjs-dist 6, legacy build) uses that older WebKit lacks and pdf.js does not bundle
// itself: Promise.withResolvers (Safari 17.4) and Array findLast / findLastIndex (Safari 15.4).
// macOS 10.15 and 11 stop at Safari 15 and 16. Imported first by main.ts and by the pdf.js worker
// (pdf-worker.ts); each is added only when missing.

type Resolvers<T> = { promise: Promise<T>; resolve: (value: T | PromiseLike<T>) => void; reject: (reason?: unknown) => void };

const P = Promise as unknown as { withResolvers?: <T>() => Resolvers<T> };
if (typeof P.withResolvers !== "function") {
  P.withResolvers = <T>(): Resolvers<T> => {
    let resolve!: Resolvers<T>["resolve"];
    let reject!: Resolvers<T>["reject"];
    const promise = new Promise<T>((res, rej) => {
      resolve = res;
      reject = rej;
    });
    return { promise, resolve, reject };
  };
}

const A = Array.prototype as unknown as Record<string, unknown>;
if (typeof A.findLastIndex !== "function") {
  Object.defineProperty(Array.prototype, "findLastIndex", {
    configurable: true,
    writable: true,
    value: function <T>(this: T[], test: (v: T, i: number, a: T[]) => unknown, thisArg?: unknown): number {
      for (let i = this.length - 1; i >= 0; i--) if (test.call(thisArg, this[i], i, this)) return i;
      return -1;
    },
  });
}
if (typeof A.findLast !== "function") {
  Object.defineProperty(Array.prototype, "findLast", {
    configurable: true,
    writable: true,
    value: function <T>(this: T[], test: (v: T, i: number, a: T[]) => unknown, thisArg?: unknown): T | undefined {
      for (let i = this.length - 1; i >= 0; i--) if (test.call(thisArg, this[i], i, this)) return this[i];
      return undefined;
    },
  });
}

export {};
