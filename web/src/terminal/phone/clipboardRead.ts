// ATTACH - what the clipboard holds, read on a tap (the key bar's Paste): its text, or its pictures.

import { isPicture } from "../upload";

export interface ClipboardContent {
  text: string;
  files: File[];
}

/** Null: this browser cannot be asked, or the reader refused. Text wins over a picture, as in a paste. */
export async function readClipboard(): Promise<ClipboardContent | null> {
  const clipboard = typeof navigator === "undefined" ? undefined : navigator.clipboard;
  if (typeof clipboard?.read !== "function") return null;
  try {
    const files: File[] = [];
    for (const item of await clipboard.read()) {
      if (item.types.includes("text/plain")) {
        const text = await (await item.getType("text/plain")).text();
        if (text !== "") return { text, files: [] };
      }
      const type = item.types.find((t) => isPicture({ type: t }));
      if (type === undefined) continue;
      const ext = type === "image/jpeg" ? "jpg" : type.slice("image/".length);
      // The name a paste event would give it.
      files.push(new File([await item.getType(type)], `image.${ext}`, { type }));
    }
    return { text: "", files };
  } catch {
    return null;
  }
}
