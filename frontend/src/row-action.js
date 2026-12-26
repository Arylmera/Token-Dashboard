// Props that make a clickable table row or list line work from the keyboard:
// it takes focus, and Enter or Space does what a click does. Keys pressed in a
// control inside the row (a tag's remove button, a rename field) stay there.
// No role is set: role="button" on a <tr> would hide its cells from readers.
export const rowAction = (run) => ({
  tabIndex: 0,
  onClick: run,
  onKeyDown: (e) => {
    if (e.target !== e.currentTarget || (e.key !== "Enter" && e.key !== " ")) return;
    e.preventDefault();
    if (!e.repeat) run(); // a held key must not toggle the row over and over
  },
});
