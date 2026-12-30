// @vitest-environment jsdom
// QUOTE - what is read of a selection in the Conversation view.
import { afterEach, describe, expect, it } from "vitest";
import { turnText } from "./domText";

afterEach(() => {
  document.body.innerHTML = "";
});

function turns(html: string): HTMLElement {
  document.body.innerHTML = `<div id="list">${html}</div>`;
  return document.getElementById("list")!;
}
const md = (html: string, id = "t-1"): string =>
  `<div data-turn="${id}"><div class="kb-convview__turnhead"><span>12:00</span><button>Copy</button></div>` +
  `<div class="kb-convview__item kb-convview__item--md"><div class="kb-cvmd">${html}</div></div></div>`;
function all(el: Node): Range {
  const r = document.createRange();
  r.selectNodeContents(el);
  return r;
}

describe("turnText", () => {
  it("a part of a sentence", () => {
    const text = turns(md("<p>use the cache here</p>")).querySelector("p")!.firstChild!;
    const r = document.createRange();
    r.setStart(text, 4);
    r.setEnd(text, 13);
    expect(turnText(r)).toBe("the cache");
  });

  it("paragraphs, lists and a quote, without the head of the turn", () => {
    const el = turns(md("<h2>Plan</h2>\n<p>One\ntwo <strong>three</strong>.</p>\n<ul>\n<li>a<ul><li>deep</li></ul></li>\n<li>b</li>\n</ul>\n<ol start=\"3\"><li>c</li><li>d</li></ol><blockquote><p>q</p></blockquote>"));
    expect(turnText(all(el))).toBe("Plan\n\nOne two three.\n\n- a\n  - deep\n- b\n\n3. c\n4. d\n\n> q");
  });

  it("code keeps its indentation and leaves its head; a path that copies itself is a word", () => {
    const el = turns(
      md(
        '<p>See <button data-kind="path" class="kb-convview__chip">src/a.ts</button> now</p>' +
          '<div class="kb-cvmd__codebox"><div class="kb-cvmd__codehead"><span>ts</span><button>Copy</button></div><pre>if (a) {\n    b();\n}\n</pre></div>',
      ),
    );
    expect(turnText(all(el))).toBe("See src/a.ts now\n\nif (a) {\n    b();\n}");
  });

  it("a table has its columns; one cell is its text", () => {
    const el = turns(md("<table><thead><tr><th>k</th><th>v</th></tr></thead><tbody><tr><td>a</td><td>1</td></tr></tbody></table>"));
    expect(turnText(all(el))).toBe("| k | v |\n| --- | --- |\n| a | 1 |");
    expect(turnText(all(el.querySelector("td")!))).toBe("a");
  });

  it("two turns are apart; what is outside the turns is not read", () => {
    const el = turns(`<p>Loading older</p>${md("<p>first</p>")}<div class="kb-convview__since">New</div>${md("<p>second</p>", "t-2")}`);
    expect(turnText(all(el))).toBe("first\n\nsecond");
    expect(turnText(all(el.querySelector("p")!))).toBe("");
  });

  it("a prompt keeps its own line breaks", () => {
    const el = turns('<div data-turn="t-1"><div class="kb-convview__item">one\n  two</div></div>');
    expect(turnText(all(el))).toBe("one\n  two");
  });
});
