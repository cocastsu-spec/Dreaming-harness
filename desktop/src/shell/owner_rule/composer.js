// One synchronous, read-only host pull after a real native menu gesture.
// This script is static. Neither notes, paths nor provider results enter JS.
(() => {
    if (location.origin !== 'https://dreaming.localhost' || document.querySelector('dialog[open]')) return null;
    const forms = document.querySelectorAll('form.chat-composer[data-owner-direct-epoch]');
    if (forms.length !== 1 || !forms[0].getClientRects().length) return null;
    const form = forms[0], get = id => form.querySelector('#' + id);
    const provider = get('chat-provider'), model = get('chat-model'), effort = get('chat-effort'), draft = get('message');
    if (!provider || !model || !effort || !draft || !['codex','claude'].includes(provider.value) ||
        [provider, model, effort, draft].some(n => n.disabled || n.selectedOptions?.[0]?.disabled) ||
        draft[Symbol.for("dreaming.owner-direct.composing")] ||
        !model.value || !draft.value.trim() || draft.value.length > 65536 ||
        !form.querySelector('button[data-action="chat.send"]:not(:disabled)')) return null;
    return [form.dataset.ownerDirectEpoch, provider.value, model.value, effort.value, draft.value];
})()
