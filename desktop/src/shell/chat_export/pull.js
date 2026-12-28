// Static, synchronous advisory read for a future genuine native menu action.
// Never use this as authority or a generic message/IPC handler.
(() => {
    try {
        if (location.origin !== 'https://dreaming.localhost' ||
            document.querySelector('dialog[open], [aria-modal="true"]')) return null;
        const one = selector => {
            const found = document.querySelectorAll(selector);
            return found.length === 1 && found[0].isConnected ? found[0] : null;
        };
        const unobscured = node => node?.isConnected &&
            !node.closest('[hidden], [inert], [aria-hidden="true"]') &&
            node.getClientRects().length > 0 &&
            getComputedStyle(node).visibility === 'visible' && getComputedStyle(node).display !== 'none';
        const conversation = one('#conversation'), history = one('#chat-history');
        if (!unobscured(conversation) || !unobscured(history) ||
            !history.closest('#app #workspace #conversation #feed') ||
            !conversation.contains(history)) return null;

        const event = new Event('dreaming:chat-export-advisory');
        document.dispatchEvent(event);
        const advisory = event.dreamingChatExportV1;
        // Drop the ephemeral metadata property before processing any body.
        event.dreamingChatExportV1 = null;
        if (typeof advisory !== 'string' || advisory.length > 1024) return null;
        const meta = JSON.parse(advisory);
        if (!Array.isArray(meta) || meta.length !== 12 ||
            meta.some(value => typeof value !== 'string') ||
            meta[0] !== 'dreaming-chat-export-v1' ||
            meta[1] !== history.getAttribute('data-chat-export-view') ||
            one('#conversation') !== conversation || one('#chat-history') !== history ||
            !unobscured(conversation) || !unobscured(history) ||
            document.querySelector('dialog[open], [aria-modal="true"]')) return null;
        const current = one('#workspace button.row[data-action="chat.open"][aria-current="true"]');
        if (!current || current.getAttribute('data-id') !== meta[6]) return null;
        const count = (raw, max) => /^(0|[1-9][0-9]*)$/.test(raw) &&
            raw.length <= 4 && Number(raw) <= max ? Number(raw) : -1;
        const rawCount = count(meta[10], 4096), expected = count(meta[11], 512);
        if (rawCount < 1 || expected < 1 || expected > rawCount ||
            history.childElementCount !== rawCount || history.childNodes.length !== rawCount) return null;

        const rows = [];
        let units = 0, bytes = 0;
        const encoder = new TextEncoder();
        for (const child of history.children) {
            // Only the literal positive body, never a title, tool or context.
            let role, body;
            if (child.matches('p.objective')) {
                role = 'user'; body = child;
            } else if (child.matches('div.answer')) {
                if (child.children.length !== 2 || child.childNodes.length !== 2 ||
                    !child.children[0].matches('strong') || !child.children[1].matches('p')) return null;
                role = 'assistant'; body = child.children[1];
            } else {
                continue;
            }
            if (!unobscured(child) || !unobscured(body) || rows.length >= expected ||
                body.childElementCount !== 0 || body.childNodes.length > 1 ||
                (body.firstChild && body.firstChild.nodeType !== Node.TEXT_NODE)) return null;
            // No innerHTML or hidden descendant; check units before copying
            // the bounded literal text. Nested Find highlights fail closed.
            const node = body.firstChild;
            units += node?.length ?? 0;
            if (units > 65536) return null;
            const text = node?.nodeValue ?? '';
            bytes += encoder.encode(text).length;
            if (bytes > 65536) return null;
            rows.push([role, text]);
        }
        if (rows.length !== expected) return null;
        const frame = [...meta, rows];
        return encoder.encode(JSON.stringify(frame)).length <= 512 * 1024 ? frame : null;
    } catch (_) {
        return null;
    }
})()
