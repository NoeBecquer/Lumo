import "./style.css";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { browserApi } from "./api";
import { LightStore } from "./light-store";

const root = document.getElementById("root");
if (root) createRoot(root).render(<App store={new LightStore(browserApi)} />);
