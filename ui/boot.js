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

// Track the actual editing node, not the last key pressed. A renderer patch
// cannot clear an expando; a replacement textarea cannot inherit the old
// IME session. This is advisory only, never a native authorization signal.
const ruleIme = Symbol.for("dreaming.owner-direct.composing");
document.addEventListener("compositionstart", ({target}) => {
  if (target instanceof HTMLTextAreaElement && target.id === "message")
    target[ruleIme] = true;
}, true);
document.addEventListener("compositionend", ({target}) => {
  if (target instanceof HTMLTextAreaElement) delete target[ruleIme];
}, true);

void boot();
