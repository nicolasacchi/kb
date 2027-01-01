import { describe, expect, it } from "vitest";
import { languageOf } from "./fileLanguage";

describe("languageOf", () => {
  it.each([
    ["src/main.RS", "", "rust"],
    ["Dockerfile", "", "docker"],
    ["Dockerfile.dev", "", "docker"],
    [".bashrc", "", "shell"],
    [".env.example", "", "shell"],
    ["Cargo.lock", "", "toml"],
    ["app.service", "", "ini"],
    ["run", "#!/usr/bin/env python3\nprint(1)", "python"],
    ["run", "#!/bin/bash\n", "shell"],
    // A name with a word of a language in it is not a file of it.
    ["go.txt", "", null],
    ["LICENSE", "words", null],
    ["notes.xyz", "", null],
  ])("%s: %s", (name, text, lang) => {
    expect(languageOf(name, text)).toBe(lang);
  });

  it.each([
    ["blocks of a web server", "http {\n  server {\n    listen 80;\n  }\n}\n", "nginx"],
    ["keys and values", "# a\n[main]\na = 1\nb: 2\n", "ini"],
    ["commands with words", "# a\nset $mod Mod4\nbindsym $mod+Return exec foot\n", "shell"],
  ])(".conf with %s", (_what, text, lang) => {
    expect(languageOf("some.conf", text)).toBe(lang);
  });

  // Read as one text it takes most of a minute, with the page standing still.
  it("a .conf of empty lines is looked at in no time", () => {
    expect(languageOf("some.conf", "\n".repeat(200_000))).toBe("shell");
  });
});
