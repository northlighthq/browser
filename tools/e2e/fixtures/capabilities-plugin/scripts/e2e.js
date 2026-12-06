// The capabilities fixture's content script, in its isolated world on
// /plugin-script.html. It leaves a global of its own (which the page must not see),
// marks the document (which the page does see), reports what it can see of the page's
// own global, and writes back what the plugin's logic answers.
globalThis.fixtureWorldMark = "isolated";
document.documentElement.dataset.pluginScript = "ran";
nl.onMessage((message) => {
  document.documentElement.dataset.pluginReply = message;
});
nl.post(JSON.stringify({ path: location.pathname, pageSecret: typeof window.pageSecret }));
