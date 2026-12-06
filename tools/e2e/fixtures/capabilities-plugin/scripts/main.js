// The capabilities fixture's script for the page's own world (`world: "MAIN"`): the page
// sees its global, and it sees no way to the plugin. It runs at `document_idle`, once
// the page's policy, which refuses `eval`, is in force.
window.fixtureMainMark = "main";
document.documentElement.dataset.pluginMain = typeof nl === "undefined" ? "no-nl" : "nl";
