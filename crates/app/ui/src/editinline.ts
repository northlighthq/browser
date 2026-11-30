// Renaming in place: groups, workspaces and containers.

/** Turns `el` into a text field to edit `value`; Enter or leaving saves, Escape cancels. */
export function editInline(el: HTMLElement, value: string, label: string, save: (value: string) => void) {
  const input = document.createElement("input");
  input.className = "inline-edit";
  input.value = value;
  input.setAttribute("aria-label", label);
  let done = false;
  const finish = (keep: boolean) => {
    if (done) return;
    done = true;
    const next = input.value.trim();
    input.replaceWith(el);
    if (keep && next && next !== value) save(next);
  };
  input.addEventListener("keydown", (e) => {
    e.stopPropagation();
    if (e.key === "Enter") finish(true);
    else if (e.key === "Escape") finish(false);
  });
  input.addEventListener("pointerdown", (e) => e.stopPropagation());
  input.addEventListener("blur", () => finish(true));
  el.replaceWith(input);
  input.focus();
  input.select();
}
