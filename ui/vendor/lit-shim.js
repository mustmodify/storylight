// The one module script: it brings lit-html in for the classic scripts (see ui/vendor/README.md). Nothing else imports.
import { html, render, nothing } from "./lit-html/lit-html.js";
import { repeat } from "./lit-html/directives/repeat.js";
window.lit = { html, render, nothing, repeat };
window.dispatchEvent(new Event("lit-ready"));
