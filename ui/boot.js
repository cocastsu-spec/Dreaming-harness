import init from "./dreaming_web.js";

performance.mark("dreaming:wasm-start");
init().catch(() => {
  document.getElementById("app").textContent =
    "Could not start Dreaming. Check the server assets and reload.";
});
