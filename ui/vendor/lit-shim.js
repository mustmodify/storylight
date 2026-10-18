// The one module script: it brings lit-html in for the classic scripts (see ui/vendor/README.md). Nothing else imports.
import { html, render, nothing, noChange } from "./lit-html/lit-html.js";
import { repeat } from "./lit-html/directives/repeat.js";
import { Directive, directive, PartType } from "./lit-html/directive.js";
window.lit = { html, render, nothing, noChange, repeat, Directive, directive, PartType };
window.dispatchEvent(new Event("lit-ready"));
