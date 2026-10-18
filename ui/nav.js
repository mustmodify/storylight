// Navigation, drawn from the store (docs/design/view-state.md, step VS3): which screen is showing is `view.screen`; the `.active` class
// on the screens and the tabs is set here, from it, and is never read back as state. Ask `onScreen("library")` instead of
// reading the class off the page.
const onScreen = (name) => SL.getState().view.screen === name;

SL.render((next, prev) => {
  if (next.view.screen === prev.view.screen) return;
  for (const [k, el] of Object.entries(views)) el.classList.toggle("active", k === next.view.screen);
  for (const [k, el] of Object.entries(tabs)) el.classList.toggle("active", k === next.view.screen);
});

/// Is a stack open (the drawer, level 2 or 3)? The store knows: the drawer is a node that slides in and out, and is not asked.
const stackOpen = () => !!SL.getState().view.library.stack;

/// The selected photos of the open stack as PATHS (what a request takes). frameSelection is a Set of file names, for the code that clicks
/// and highlights figures; a request about the selected photos asks this.
const selectedFramePaths = () => SL.getState().view.library.selection.photos.slice();
