import { createRoot } from "react-dom/client";
import { AttachmentViewer } from "../src/features/reader/attachment-viewer";
import i18next from "../src/i18n";

export async function mountTablePreview(container: HTMLElement) {
  await i18next.changeLanguage("en");
  const root = createRoot(container);
  return (attachmentKey: string, filename: string, contentType: string) => {
    root.render(<AttachmentViewer spec={{ articleId: "paper", title: "Paper", attachmentKey, filename, contentType }} />);
  };
}
