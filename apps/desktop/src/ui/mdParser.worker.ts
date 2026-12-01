import { parseMarkdown } from "./mdParser";

self.onmessage = (event: MessageEvent<string>) => {
  try {
    self.postMessage(parseMarkdown(event.data));
  } catch {
    self.postMessage(null);
  }
};
