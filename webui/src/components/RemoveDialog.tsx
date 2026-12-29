import { useEffect } from "react";
import { DialogFrame } from "./DialogFrame.tsx";

/** 削除は取り消せないので、消す前に確かめる */
export function RemoveDialog({ name, onRemove, onClose }: { name: string; onRemove: () => void; onClose: () => void }) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  return (
    <DialogFrame onClose={onClose}>
      <div className="dialog" role="alertdialog" aria-label="削除" onClick={(e) => e.stopPropagation()}>
        <h2>{name} を削除しますか</h2>
        <p>この操作は取り消せません。</p>
        <div className="buttons">
          <button type="button" autoFocus onClick={onClose}>
            やめる
          </button>
          <button type="button" className="danger" onClick={onRemove}>
            削除
          </button>
        </div>
      </div>
    </DialogFrame>
  );
}
