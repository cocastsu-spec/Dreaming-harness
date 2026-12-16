/**
 * Keep the shell honest when either the generated JS dependency or Wasm
 * fails to load. A failed launch never attempts a workspace command.
 */
function showStartupFailure() {
  const splash = document.createElement("main");
  splash.className = "center";
  const panel = document.createElement("div");
  panel.className = "connection";
  const message = document.createElement("p");
  message.setAttribute("role", "alert");
  message.textContent = "Could not start Dreaming. Reload to try again.";
  const reload = document.createElement("button");
  reload.type = "button";
  reload.className = "primary";
  reload.textContent = "Reload Dreaming";
  reload.addEventListener("click", (event) => {
    if (event.isTrusted) location.reload();
  });
  panel.append(message, reload);
  splash.append(panel);
  document.getElementById("app")?.replaceChildren(splash);
}

async function boot() {
  try {
    const { default: init } = await import("./dreaming_web.js");
    performance.mark("dreaming:wasm-start");
    await init();
  } catch {
    showStartupFailure();
  }
}

void boot();
