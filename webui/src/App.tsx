import { useCallback, useLayoutEffect, useState } from "react";
import { CenterPane } from "./components/CenterPane.tsx";
import { PropertyPane } from "./components/PropertyPane.tsx";
import { SettingsDialog } from "./components/SettingsDialog.tsx";
import { NamesDialog } from "./components/NamesDialog.tsx";
import { TopBar } from "./components/TopBar.tsx";
import { TreePane } from "./components/TreePane.tsx";
import { CreateDialog } from "./components/CreateDialog.tsx";
import type { FactoryInfo } from "./factories.ts";
import { categoryKey, type Model } from "./model.ts";
import { LookContext, applyAppearance, type Appearance } from "./look.ts";
import { loadSettings, pollIntervalMs, saveSettings, type Settings } from "./settings.ts";
import type { TermKey } from "./terms.ts";
import { useSystemModel } from "./useSystemModel.ts";
import { defaultPaneOpen, useLayoutMode, type LayoutMode } from "./useLayoutMode.ts";

/** ツリーでその要素を見せるために開いておく節の鍵 */
function ancestorKeys(model: Model, key: string): string[] {
  const e = model.elements.get(key);
  if (!e) return [];
  const keys: string[] = [];
  const term: TermKey | null =
    e.kind === "system"
      ? null
      : e.kind === "containerProcess"
        ? e.containerKey
          ? "container"
          : "containerProcess"
        : e.kind;
  if (term) keys.push(e.systemKey, categoryKey(e.systemKey, term));
  if (e.kind === "containerProcess" && e.containerKey) keys.push(e.containerKey);
  // 副系なら親の系をたどる(副系の鍵は「親の鍵.UUID」)
  for (let sys = e.systemKey, i = sys.lastIndexOf("."); i >= 0; i = sys.lastIndexOf(".")) {
    sys = sys.slice(0, i);
    keys.push(sys, categoryKey(sys, "subsystem"));
  }
  return keys;
}

export default function App() {
  const [settings, setSettings] = useState<Settings>(loadSettings);
  const [settingsOpen, setSettingsOpen] = useState(false);
  // 設定で選んでいる途中の見た目。保存するまでは試しに当てるだけ
  const [preview, setPreview] = useState<Appearance | null>(null);
  const { look, accent } = preview ?? settings;
  useLayoutEffect(() => applyAppearance({ look, accent }), [look, accent]);
  const closeSettings = () => {
    setPreview(null);
    setSettingsOpen(false);
  };
  // この計算機で動いている系の一覧(#618)
  const [namesOpen, setNamesOpen] = useState(false);
  // 生成器の「＋」で開く、作るダイアログ
  const [creating, setCreating] = useState<FactoryInfo | null>(null);
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(new Set());

  // 左右の欄を出すか。画面の幅で並べ方が変わったら、その並べ方の初めの状態に戻す
  const mode = useLayoutMode();
  const [panes, setPanes] = useState<{ mode: LayoutMode; tree: boolean; props: boolean }>(() => ({
    mode,
    ...defaultPaneOpen(mode),
  }));
  if (panes.mode !== mode) setPanes({ mode, ...defaultPaneOpen(mode) });
  const overlayTree = mode === "narrow";
  const overlayProps = mode !== "wide";
  const togglePane = useCallback(
    (pane: "tree" | "props") =>
      setPanes((p) => {
        const next = { ...p, [pane]: !p[pane] };
        // 狭い画面では引き出す欄は 1 つだけ
        if (p.mode === "narrow" && next[pane]) next[pane === "tree" ? "props" : "tree"] = false;
        return next;
      }),
    [],
  );
  const closeOverlays = useCallback(
    () => setPanes((p) => ({ ...p, tree: overlayTree ? false : p.tree, props: overlayProps ? false : p.props })),
    [overlayTree, overlayProps],
  );
  const { model, error, updatedAt, refresh } = useSystemModel(
    settings.serverUrl,
    pollIntervalMs(settings),
  );

  const toggle = useCallback((key: string) => {
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (!next.delete(key)) next.add(key);
      return next;
    });
  }, []);

  /** 要素を選ぶ。ツリーで畳まれていたら開く */
  const select = useCallback(
    (key: string) => {
      setSelectedKey(key);
      if (!model) return;
      const keys = ancestorKeys(model, key);
      setCollapsed((prev) => (keys.some((k) => prev.has(k)) ? new Set([...prev].filter((k) => !keys.includes(k))) : prev));
    },
    [model],
  );

  const appClass = [
    "app",
    `layout-${mode}`,
    panes.tree ? "tree-open" : "tree-closed",
    panes.props ? "props-open" : "props-closed",
  ].join(" ");
  const overlayOpen = (overlayTree && panes.tree) || (overlayProps && panes.props);

  return (
    <LookContext value={look}>
      <div className={appClass}>
        <TopBar
          settings={settings}
          error={error}
          updatedAt={updatedAt}
          onRefresh={refresh}
          treeOpen={panes.tree}
          propsOpen={panes.props}
          onTogglePane={togglePane}
        />
        <TreePane
          model={model}
          error={error}
          selectedKey={selectedKey}
          collapsed={collapsed}
          onSelect={(key) => {
            select(key);
            // 引き出したツリーから選んだら、ツリーを閉じて図と性質欄を見せる
            if (overlayTree) setPanes((p) => ({ ...p, tree: false, props: true }));
          }}
          onToggle={toggle}
          onOpenSettings={() => setSettingsOpen(true)}
          onOpenNames={() => setNamesOpen(true)}
          onCreate={setCreating}
        />
        <CenterPane
          appearanceKey={`${look}|${accent}`}
          model={model}
          serverUrl={settings.serverUrl}
          selectedKey={selectedKey}
          onSelect={(key) => (key ? select(key) : setSelectedKey(null))}
          onChanged={refresh}
          onOpenDetails={panes.props ? undefined : () => togglePane("props")}
        />
        {overlayOpen && <div className="pane-backdrop" onClick={closeOverlays} aria-hidden="true" />}
        <PropertyPane model={model} selectedKey={selectedKey} onSelect={select} serverUrl={settings.serverUrl} />
        {creating && model && (
          <CreateDialog
            key={`${creating.kind}|${creating.typeName}`}
            model={model}
            factory={creating}
            serverUrl={settings.serverUrl}
            onDone={() => {
              setCreating(null);
              refresh();
            }}
            onClose={() => setCreating(null)}
          />
        )}
        {namesOpen && (
          <NamesDialog
            serverUrl={settings.serverUrl}
            currentUuid={model?.root.uuid ?? null}
            onClose={() => setNamesOpen(false)}
          />
        )}
        {settingsOpen && (
          <SettingsDialog
            settings={settings}
            onPreview={setPreview}
            onSave={(s) => {
              saveSettings(s);
              setSettings(s);
              closeSettings();
            }}
            onClose={closeSettings}
          />
        )}
      </div>
    </LookContext>
  );
}
