// AGENTVIEW - what an agent gave back, as Markdown, for Copy and Quote. A text is given on as it is; the fields of a
// structured answer become `**Label:** value`, lists as lists, records as numbered items. Never JSON.

import type { TermAgentField } from "../../api/generated/TermAgentField";
import type { TermAgentGave } from "../../api/generated/TermAgentGave";
import type { TermAgentValue } from "../../api/generated/TermAgentValue";

const MORE = (n: number): string => `(${n} more)`;

const indent = (text: string, by: string): string => text.replace(/\n(?!\n|$)/g, `\n${by}`);

/** One value: a text that fits behind its label, or lines that stand under it. */
function valueLines(v: TermAgentValue): { inline: string } | { block: string[] } {
  switch (v.kind) {
    case "text":
      return v.text.includes("\n") ? { block: v.text.split("\n") } : { inline: v.text };
    case "number":
      return { inline: v.text };
    case "flag":
      return { inline: v.on ? "Yes" : "No" };
    case "empty":
      return { inline: "Nothing" };
    case "list":
      return { block: ["", ...v.items.map((x) => `- ${indent(x, "  ")}`), ...(v.more > 0 ? [`- ${MORE(v.more)}`] : [])] };
    case "records":
      return {
        block: [
          "",
          ...v.records.map((r, i) => {
            const mark = `${i + 1}. `;
            return `${mark}${indent(recordLines(r).join("\n"), " ".repeat(mark.length))}`;
          }),
          ...(v.more > 0 ? [`\n${MORE(v.more)}`] : []),
        ],
      };
    case "record":
      return { block: ["", ...v.fields.map((f) => `- ${indent(fieldText(f), "  ")}`)] };
  }
}

const recordLines = (fields: readonly TermAgentField[]): string[] => fields.map(fieldText);

function fieldText(f: TermAgentField): string {
  const v = valueLines(f.value);
  const body = "inline" in v ? v.inline : v.block.join("\n");
  if (f.label === "") return body.replace(/^\n/, "");
  return "inline" in v ? `**${f.label}:** ${body}` : `**${f.label}:**\n${body}`;
}

export function answerMarkdown(gave: TermAgentGave): string {
  if (gave.fields === undefined) return gave.text ?? "";
  return gave.fields.map(fieldText).join("\n\n");
}
