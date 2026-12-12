// Enrich only the disposable native fixture through Pi's public in-memory SDK.
// This creates an abandoned branch, a replacement, and visible/hidden custom
// messages without opening a writable conversation or loading extensions.
import { readFileSync, writeFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
const { SessionManager, parseSessionEntries } = await import(pathToFileURL(process.argv[2]).href);
const file = process.argv[3];
const entries = parseSessionEntries(readFileSync(file, 'utf8'));
const manager = SessionManager.inMemory(entries[0].cwd, undefined, entries);
const user = manager.getEntries().find(e => e.type === 'message' && e.message.role === 'user');
manager.branch(user.id);
manager.appendMessage({
    role: 'assistant', provider: 'spi032-local', model: 'reasoner',
    content: [{ type: 'text', text: 'SPI032 alternate branch chosen' }],
    stopReason: 'stop', timestamp: Date.now(), api: 'openai-completions',
    usage: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, totalTokens: 0,
        cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } },
});
manager.appendCustomMessageEntry('spi032-notice', 'SPI032 visible extension notice', true);
manager.appendCustomMessageEntry('spi032-hidden', 'SPI032 hidden extension state', false);
manager.appendContextEdit(user.id, { content: 'SPI032 revised saved question' });
writeFileSync(file, [manager.getHeader(), ...manager.getEntries()].map(e => JSON.stringify(e) + '\n').join(''));
writeFileSync(process.argv[4], JSON.stringify(manager.buildSessionContext(), null, 2));
