/// The sandbox flags of a frame that shows an artifact: the same words as `kb_core::iframe::SANDBOX_FLAGS`. The frame
/// is on the artifact's own origin (`<kb>--<id>.artifacts.<root>`), so allow-same-origin means its own, not the page's.
/// allow-popups-to-escape-sandbox lets a link opened in a new tab be an ordinary page.
export const ARTIFACT_SANDBOX =
  "allow-scripts allow-same-origin allow-popups allow-popups-to-escape-sandbox " +
  "allow-forms allow-modals allow-downloads";
