import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { gatewayBinaryRequest } from "@/gateway";
import type { ContextResource } from "./context-model";

export function ContextPreview({ resource, imagePath }: { resource: ContextResource; imagePath?: string }) {
  const [zoom, setZoom] = useState(false);
  const [url, setUrl] = useState("");
  const [failed, setFailed] = useState(false);
  const { t } = useTranslation("context");
  useEffect(() => {
    if (!imagePath) return;
    const controller = new AbortController();
    let objectUrl: string | undefined;
    void gatewayBinaryRequest("GET", imagePath, undefined, controller.signal)
      .then(response => response.blob())
      .then(blob => {
        if (controller.signal.aborted) return;
        objectUrl = URL.createObjectURL(blob);
        setUrl(objectUrl);
      })
      .catch(() => { if (!controller.signal.aborted) setFailed(true); });
    return () => {
      controller.abort();
      if (objectUrl) URL.revokeObjectURL(objectUrl);
    };
  }, [imagePath]);
  const src = url || (/^data:image\/(png|jpeg|webp|gif);base64,/.test(resource.content) ? resource.content : "");
  return <>
    {resource.kind === "image" ? (
      src ? <div className="max-h-[65dvh] overflow-auto">
        <button type="button" aria-label={t(zoom ? "tray.fitImage" : "tray.zoomImage")} aria-pressed={zoom}
          className={zoom ? "cursor-zoom-out" : "cursor-zoom-in"} onClick={() => setZoom(value => !value)}>
          <img src={src} alt={resource.title} className={zoom ? "max-w-none" : "max-h-[60dvh] max-w-full object-contain"} />
        </button>
        <div><a className="text-xs underline" href={src} download={resource.title}>{t("tray.saveImage")}</a></div>
      </div>
        : <p className="text-xs">{t(imagePath && !failed ? "tray.loadingImage" : "tray.imageUnavailable")}</p>
    ) : <pre className="whitespace-pre-wrap break-words text-xs" data-draft-context-content>{resource.content}</pre>}
    {resource.description && <p className="whitespace-pre-wrap break-words text-xs">{resource.description}</p>}
  </>;
}
