// Read-only Pi 1.9/1.10 SDK adapter. No AgentSession, extensions, prompts or history
// writes. The SDK's listAll(dir) silently skips I/O/parse failures, so verify
// discovery completeness before treating a result as an empty project.
import { readdir, readFile, realpath, access, stat } from 'node:fs/promises';
import { constants } from 'node:fs';
import { homedir } from 'node:os';
import { dirname, isAbsolute, join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const absolute = value => typeof value === 'string' && isAbsolute(value);
const uuid = value => typeof value === 'string' && /^[a-f\d]{8}(-[a-f\d]{4}){3}-[a-f\d]{12}$/i.test(value);
// Pi 1.9 assertValidSessionId also permits CLI --session-id custom IDs.
// Saved IDE associations above/below deliberately keep their UUID contract.
const piSessionId = value => typeof value === 'string' && /^[A-Za-z0-9](?:[A-Za-z0-9._-]*[A-Za-z0-9])?$/.test(value);
const canonical = async path => {
    try { return await realpath(path); }
    catch (error) { if (error.code === 'ENOENT') return resolve(path); throw error; }
};
const entries = async path => {
    try { return await readdir(path); }
    catch (error) { if (error.code === 'ENOENT') return []; throw error; }
};
const display = value => typeof value === 'string'
    ? [...value.replace(/[\u0000-\u001f\u007f]/g, ' ')].slice(0, 160).join('') : '';

try {
    let input = '';
    for await (const chunk of process.stdin) {
        input += chunk;
        if (input.length > 65536) throw new Error('request too large');
    }
    const { project, stateDir, selected, includeHistory } = JSON.parse(input);
    if (!absolute(project) || !absolute(stateDir)) throw new Error('invalid paths');
    const owner = await canonical(project);
    const associations = new Map();
    const mappingDir = join(stateDir, 'session-associations');
    for (const name of await entries(mappingDir)) {
        if (!name.endsWith('.json') || name.startsWith('.')) continue;
        const record = JSON.parse(await readFile(join(mappingDir, name), 'utf8'));
        if (record.version !== 1 || !uuid(record.session_id) || name !== `${record.session_id}.json`
            || !absolute(record.session_file) || !absolute(record.project_path) || !absolute(record.effective_cwd)) {
            throw new Error('invalid saved association');
        }
        associations.set(record.session_id, record);
    }
    const { SessionManager, SettingsManager, getAgentDir, parseSessionEntries } = await import(pathToFileURL(process.argv[1]).href);
    // Match Pi CLI's startup session-dir precedence; no credentials/resources
    // are loaded and no trust is granted by this read-only settings lookup.
    const settings = SettingsManager.create(owner);
    if (settings.drainErrors().length) throw new Error('settings unavailable');
    const configured = process.env.PI_CODING_AGENT_SESSION_DIR || settings.getSessionDir();
    const expand = path => path === '~' ? homedir() : path.startsWith('~/') ? join(homedir(), path.slice(2)) : path;
    const defaultDir = join(getAgentDir(), 'sessions', `--${owner.replace(/^[/\\]/, '').replace(/[/\\:]/g, '-')}--`);
    const projectDir = configured ? resolve(expand(configured)) : defaultDir;
    const directories = new Set([projectDir]);
    for (const record of associations.values()) {
        if (await canonical(record.project_path) === owner) directories.add(dirname(record.session_file));
    }
    const rows = new Map();
    for (const dir of directories) {
        const files = (await entries(dir)).filter(name => name.endsWith('.jsonl')).map(name => join(dir, name));
        if (!files.length) continue;
        for (const path of files) await access(path, constants.R_OK);
        const sessions = await SessionManager.listAll(dir);
        const found = new Set(sessions.map(session => resolve(session.path)));
        if (files.some(path => !found.has(resolve(path)))) throw new Error('incomplete Pi enumeration');
        for (const session of sessions) {
            if (!piSessionId(session.id) || !absolute(session.path) || !absolute(session.cwd)) throw new Error('invalid Pi identity');
            const cwd = await canonical(session.cwd);
            const binding = associations.get(session.id);
            if (binding) {
                // Saved parent ownership wins over a cwd heuristic. A changed
                // file/identity/cwd is not silently reassigned to this project.
                if (await canonical(binding.project_path) !== owner) continue;
                if (await canonical(binding.session_file) !== await canonical(session.path)
                    || await canonical(binding.effective_cwd) !== cwd) throw new Error('association mismatch');
            } else if (cwd !== owner || resolve(dir) !== resolve(projectDir)) continue;
            const path = await canonical(session.path);
            if (selected && path !== await canonical(selected)) continue;
            let saved = {};
            if (selected) {
                // SDK projection, not an IDE history parser or writable manager.
                // Read again at handoff so settings/ownership cannot be a stale row.
                const info = await stat(path);
                if (!info.isFile() || info.size > 32 * 1024 * 1024) throw new Error('history too large');
                const content = await readFile(path);
                if (content.length > 32 * 1024 * 1024) throw new Error('history too large');
                const entries = parseSessionEntries(content.toString('utf8'));
                const header = entries[0];
                if (header?.type !== 'session' || entries.filter(e => e.type === 'session').length !== 1
                    || header.id !== session.id || await canonical(header.cwd) !== cwd) throw new Error('history changed');
                const memory = SessionManager.inMemory(cwd, undefined, entries);
                const branch = memory.getBranch();
                const context = memory.buildSessionContext();
                // Physical responses can supersede an older selection (CLI
                // fallback). A registered virtual model is the exception;
                // resolve that classification through Pi's catalog at handoff.
                const change = branch.findLast(e => e.type === 'model_change');
                const model = context.model;
                saved = {
                    savedModel: model ? {provider: model.provider, id: model.modelId} : null,
                    explicitModel: change ? {provider: change.provider, id: change.modelId} : null,
                    savedThinking: branch.some(e => e.type === 'thinking_level_change') ? context.thinkingLevel : null,
                    // The same SDK context used by live get_messages: active
                    // ancestry, compaction, custom messages and saved edits.
                    // No writable SessionManager or AgentSession is opened.
                    ...(includeHistory ? { history: context.messages } : {}),
                };
            }
            rows.set(path, {
                id: session.id, path, cwd,
                // Keep the original spelling for immutable SPI-029 bindings;
                // canonical path remains the discovery/dedup identity.
                launchPath: binding?.session_file ?? path,
                title: display(session.name) || display(session.firstMessage) || 'Untitled Pi session',
                modified: new Date(session.modified).toISOString(),
                messages: session.messageCount,
                associated: !!binding, ...saved,
            });
        }
    }
    const sessions = [...rows.values()].sort((a, b) => b.modified.localeCompare(a.modified) || a.path.localeCompare(b.path));
    if (sessions.length > 2000) throw new Error('too many sessions');
    process.stdout.write(JSON.stringify(sessions));
} catch {
    // Raw SDK/FS errors can contain private history or configuration. The UI
    // supplies safe recovery guidance rather than relaying these diagnostics.
    process.exitCode = 1;
}
