import { useState } from "react";
import { MIN_POLL_INTERVAL_SEC, type Settings } from "../settings.ts";
import { ACCENTS, LOOKS, LOOK_COLORS, type Appearance } from "../look.ts";
import { DialogFrame } from "./DialogFrame.tsx";

interface Props {
  settings: Settings;
  /** 選んだ見た目を、保存する前に画面で試す */
  onPreview: (a: Appearance) => void;
  onSave: (s: Settings) => void;
  onClose: () => void;
}

export function SettingsDialog({ settings, onPreview, onSave, onClose }: Props) {
  const [serverUrl, setServerUrl] = useState(settings.serverUrl);
  const [intervalInput, setIntervalInput] = useState(String(settings.pollIntervalSec));

  const [appearance, setAppearance] = useState<Appearance>({ look: settings.look, accent: settings.accent });
  const { look, accent } = appearance;
  const choose = (change: Partial<Appearance>) => {
    const next = { ...appearance, ...change };
    setAppearance(next);
    onPreview(next);
  };

  const save = () => {
    const n = Number(intervalInput);
    onSave({
      ...appearance,
      serverUrl: serverUrl.trim(),
      pollIntervalSec: Number.isFinite(n) ? n : settings.pollIntervalSec,
    });
  };

  return (
    <DialogFrame onClose={onClose}>
      <form
        className="dialog"
        onClick={(e) => e.stopPropagation()}
        onSubmit={(e) => {
          e.preventDefault();
          save();
        }}
      >
        <h2>設定</h2>
        <label>
          接続先
          <input
            type="text"
            value={serverUrl}
            placeholder={window.location.origin}
            onChange={(e) => setServerUrl(e.target.value)}
          />
          <span className="hint">空なら画面と同じ場所。別の場所の juiz には CORS の設定が要ります</span>
        </label>
        <label>
          更新間隔(秒)
          <input
            type="number"
            step="0.5"
            value={intervalInput}
            onChange={(e) => setIntervalInput(e.target.value)}
          />
          <span className="hint">
            0 以下で自動更新なし(更新ボタンだけ)。最短 {MIN_POLL_INTERVAL_SEC} 秒
          </span>
        </label>
        <fieldset className="look-choice">
          <legend>見た目</legend>
          {LOOKS.map((l) => (
            <label key={l.key}>
              <input type="radio" name="look" checked={look === l.key} onChange={() => choose({ look: l.key })} />
              {l.label}
            </label>
          ))}
        </fieldset>
        <fieldset className="accent-choice">
          <legend>基調の色</legend>
          {[{ color: null, label: "元の色" }, ...ACCENTS].map((a) => (
            <button
              key={a.label}
              type="button"
              className="accent-swatch"
              style={{ background: a.color ?? LOOK_COLORS[look].accent }}
              title={a.label}
              aria-label={a.label}
              aria-pressed={accent === a.color}
              onClick={() => choose({ accent: a.color })}
            />
          ))}
          <input
            type="color"
            title="ほかの色"
            aria-label="ほかの色"
            value={accent ?? LOOK_COLORS[look].accent}
            onChange={(e) => choose({ accent: e.target.value })}
          />
          <span className="hint">図の種類ごとの色は変わりません。暗い色は読める明るさに直します</span>
        </fieldset>
        <div className="buttons">
          <button type="button" onClick={onClose}>
            取消
          </button>
          <button type="submit">保存</button>
        </div>
      </form>
    </DialogFrame>
  );
}
