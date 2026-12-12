// Scripted external Pi SDK boundary. The production helper still reads the
// real filesystem, validates saved ownership and performs all project scoping.
import { readFile, readdir } from 'node:fs/promises';
import { existsSync } from 'node:fs';
import { dirname, join } from 'node:path';
export const getAgentDir = () => process.env.PI_CODING_AGENT_DIR;
const root = dirname(getAgentDir());
export const SettingsManager = { create: () => ({ getSessionDir: () => undefined, drainErrors: () => [] }) };
export const parseSessionEntries = content => content.trim().split('\n').map(line => JSON.parse(line));
export const SessionManager = {
    inMemory(cwd, options, entries) {
        const branch = entries.filter(e => e.type !== 'session');
        return {
            getBranch: () => branch,
            buildSessionContext: () => ({
                // This boundary fixture supports linear messages only. The
                // native SPI-032 test exercises real SDK branch/edit semantics.
                messages: branch.flatMap(e => e.type === 'message' ? [e.message]
                    : e.type === 'custom_message' ? [{role: 'custom', content: e.content, display: e.display}] : []),
                thinkingLevel: branch.findLast(e => e.type === 'thinking_level_change')?.thinkingLevel ?? 'off',
                model: (() => {
                    const answer = branch.findLast(e => e.type === 'message' && e.message?.role === 'assistant');
                    const change = branch.findLast(e => e.type === 'model_change');
                    return answer ? {provider: answer.message.provider, modelId: answer.message.model}
                        : change ? {provider: change.provider, modelId: change.modelId} : null;
                })(),
            }),
        };
    },
    async listAll(dir) {
        if (existsSync(join(root, 'sdk-fail'))) throw new Error('synthetic-secret-SPI030');
        const result = [];
        for (const name of await readdir(dir)) {
            if (!name.endsWith('.jsonl')) continue;
            const path = join(dir, name);
            let header;
            try { header = JSON.parse((await readFile(path, 'utf8')).split('\n')[0]); }
            catch { continue; } // Pi's best-effort corrupt-history behavior.
            result.push({ path, id: header.id, cwd: header.cwd, name: header.name,
                firstMessage: 'Scripted IDE session', modified: new Date('2026-01-01T00:00:00Z'), messageCount: 1 });
        }
        return result;
    },
};
