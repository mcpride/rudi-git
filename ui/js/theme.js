// Colour theme: "system", "light" or "dark", stored like the other settings of the desktop app
// (localStorage "rudi.theme", see backend.js). This classic script runs in <head> before the
// page is drawn, so a dark theme never flashes light. It always sets <html data-theme> to the
// theme in effect ("light" or "dark") and follows the system while the choice is "system".
(() => {
  const query = window.matchMedia("(prefers-color-scheme: dark)");
  let choice = "system";
  try {
    const stored = JSON.parse(localStorage.getItem("rudi.theme"));
    if (stored === "light" || stored === "dark") choice = stored;
  } catch {
    // no stored choice, or no localStorage: follow the system
  }
  const apply = () => {
    document.documentElement.dataset.theme = choice === "system" ? (query.matches ? "dark" : "light") : choice;
  };
  query.addEventListener("change", () => choice === "system" && apply());
  apply();
  window.rudiTheme = {
    get: () => choice,
    set: (value) => {
      choice = value === "light" || value === "dark" ? value : "system";
      apply();
    },
  };
})();
