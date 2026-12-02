// A module that throws while it is loaded, before any widget is declared.

export const settings = (() => {
  throw new Error("configuration missing");
})();
