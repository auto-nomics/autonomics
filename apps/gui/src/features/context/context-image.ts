import type { ContextResource } from "./context-model";

const imageTypes = new Set(["image/png", "image/jpeg", "image/webp", "image/gif"]);

export function supportsContextImage(type: string): boolean {
  return imageTypes.has(type);
}

export function readContextImage(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      if (typeof reader.result === "string") resolve(reader.result);
      else reject(new Error("Image data unavailable"));
    };
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(blob);
  });
}

export function splitContextImages(resources: ContextResource[]) {
  const attachments: { name: string; mime_type: string; data: string }[] = [];
  const references = resources.map(resource => {
    if (resource.kind !== "image") return resource;
    const match = /^data:(image\/(png|jpeg|webp|gif));base64,/.exec(resource.content);
    if (match && resource.content.length > match[0].length) {
      attachments.push({ name: resource.title, mime_type: match[1], data: resource.content.slice(match[0].length) });
    }
    return { ...resource, content: "" };
  });
  return { attachments, references };
}
