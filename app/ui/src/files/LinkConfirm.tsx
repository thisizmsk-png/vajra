// The confirm-before-browser dialog for a web link, shared by the Markdown viewer and the terminal. The person sees the
// whole address before anything opens, and only the core opens it (it refuses any scheme but http(s) as well).
import { useEffect, useState } from "react";
import { AlertDialog } from "../../components/ui/base";
import { S } from "../../strings";
import { filesApi } from "./api";
import { isLocalAddress, textMismatch } from "./links";
import "./files.css";

export type WebLink = { url: string; text: string };

/** Only an http(s) address with no user part is offered at all: anything else is dropped before the dialog. */
export function isWebAddress(url: string): boolean {
  try {
    const u = new URL(url);
    return (u.protocol === "http:" || u.protocol === "https:") && !u.username && !u.password && !!u.hostname;
  } catch {
    return false;
  }
}

export function LinkConfirm({ link, onDone }: { link: WebLink | null; onDone: () => void }) {
  const [failed, setFailed] = useState(false);
  const url = link?.url ?? null;
  useEffect(() => setFailed(false), [url]);
  // Before the browser: text that names another site than the address, and an address on this computer or network.
  const mismatch = !!link && textMismatch(link.text, link.url);
  const local = !!url && isLocalAddress(url);
  return (
    <AlertDialog
      open={!!url}
      title={S.files.md.linkTitle}
      confirmLabel={S.files.md.linkOpen}
      onCancel={onDone}
      onConfirm={() => {
        if (!url) return;
        filesApi.openLink(url).then(onDone, () => setFailed(true));
      }}
    >
      <p>{S.files.md.linkBody}</p>
      <p className="v-files__url">{url}</p>
      {mismatch && link && <p role="alert" className="v-files__error">{S.files.md.linkMismatch(link.text)}</p>}
      {local && <p role="alert" className="v-files__error">{S.files.md.linkLocal}</p>}
      {failed && <p role="alert" className="v-files__error">{S.files.md.linkFailed}</p>}
    </AlertDialog>
  );
}
