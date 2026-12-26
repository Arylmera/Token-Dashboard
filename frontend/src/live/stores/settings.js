import { createStore } from "./create-store.js";

const MOTION_KEY = "praetorium.reduceMotion";
const reduceMotionStore = createStore(localStorage.getItem(MOTION_KEY) === "1");
export function applyReduceMotion() {
  document.documentElement.setAttribute("data-reduce-motion", reduceMotionStore.get() ? "1" : "0");
}

const LAYOUT_KEY = "praetorium.layout";
export const layoutNameStore = createStore(
  localStorage.getItem(LAYOUT_KEY) || "hierarchical");
export function setLayout(v) {
  localStorage.setItem(LAYOUT_KEY, v);
  layoutNameStore.set(v);
}
