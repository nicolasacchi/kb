// SHAREFILES — /send-file. Deliberately NOT under /terminals/*: that prefix
// takes any `[a-z0-9]{1,32}` terminal id, and "send-file" must never be one.
import type { ReactElement } from "react";
import SendFilePage from "../terminal/sendfile/SendFilePage";

export default function UploadFileRoute(): ReactElement {
  return <SendFilePage />;
}
