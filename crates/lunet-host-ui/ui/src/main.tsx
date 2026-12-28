import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import "./styles/app.css";

const surface = new URLSearchParams(location.search).get("window") === "approval" ? "approval" : "main";
document.title = surface === "approval" ? "确认配对请求 · LanGameOS Lunet" : "LanGameOS Lunet";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App surface={surface} />
  </StrictMode>,
);
