// The stock UMD bundle attaches to window when imported as a browser module.
import * as bundle from "./markdown-it-task-lists.min.js";
// Node test runners may expose the same UMD file through CommonJS interop.
export default (typeof window !== "undefined" && window.markdownitTaskLists) || globalThis.markdownitTaskLists || bundle.default;
