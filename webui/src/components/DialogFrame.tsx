import { HudSheet, useLeaveGhost } from "miralume/react";
import type { ReactNode } from "react";

/** 閉じるアニメーションの長さ(ms)。layout.css の dialog-out と合わせる */
const DIALOG_LEAVE_MS = 160;

/** ダイアログの後ろの幕と、角を切った枠。中に .dialog を 1 つ置く */
export function DialogFrame({ onClose, children }: { onClose: () => void; children: ReactNode }) {
  const ref = useLeaveGhost<HTMLDivElement>(DIALOG_LEAVE_MS);
  return (
    <div ref={ref} className="dialog-backdrop" onClick={onClose}>
      <HudSheet>{children}</HudSheet>
    </div>
  );
}
