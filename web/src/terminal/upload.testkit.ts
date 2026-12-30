// FUTERMPASTE — a DataTransfer lookalike for jsdom tests. Not a test file.

/** A DataTransfer lookalike (jsdom has none). `text`: its plain text. `folders`: dropped folders, by name. */
export function fakeDt(parts: { types?: string[]; files?: File[]; text?: string; folders?: string[] }): DataTransfer {
  const files = parts.files ?? [];
  // A browser lists a folder among the files too, as something that cannot be read.
  const folders = (parts.folders ?? []).map((name) => ({ name, file: new File([], name) }));
  return {
    types: parts.types ?? [],
    files: [...files, ...folders.map((d) => d.file)],
    items: [
      ...files.map((f) => ({ kind: "file", type: f.type, getAsFile: () => f, webkitGetAsEntry: () => ({ isDirectory: false, name: f.name }) })),
      ...folders.map((d) => ({ kind: "file", type: "", getAsFile: () => d.file, webkitGetAsEntry: () => ({ isDirectory: true, name: d.name }) })),
    ],
    ...(parts.text === undefined ? {} : { getData: (type: string) => (type === "text/plain" ? parts.text : "") }),
  } as unknown as DataTransfer;
}
