import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "@xyflow/react/dist/style.css";
import "./styles/fonts.css";
import "./styles/theme.css";
import "./styles/layout.css";
import "miralume/styles.css";
import App from "./App.tsx";
import { applyAppearance } from "./look.ts";
import { loadSettings } from "./settings.ts";

// 初めの描画で別の見た目がちらつかないよう、先に当てておく
applyAppearance(loadSettings());

const root = document.getElementById("root");
if (!root) throw new Error("#root が見つかりません");

createRoot(root).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
