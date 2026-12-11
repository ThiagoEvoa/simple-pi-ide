// Scripted external Pi SDK boundary. The production helper still reads the
// real filesystem, validates saved ownership and performs all project scoping.
import { readFile, readdir } from 'node:fs/promises';
import { existsSync } from 'node:fs';
import { dirname, join } from 'node:path';
export const getAgentDir = () => process.env.PI_CODING_AGENT_DIR;
const root = dirname(getAgentDir());
export const SettingsManager = { create: () => ({ getSessionDir: () => undefined, drainErrors: () => [] }) };
export const SessionManager = {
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
