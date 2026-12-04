#!/usr/bin/env -S node --disable-warning=MODULE_TYPELESS_PACKAGE_JSON
// Checks the relative links in every tracked Markdown file: the target file
// must exist, and a `#anchor` into a Markdown file must match one of its
// headings (or an explicit `<a name>` / `id`) under GitHub's slug rules.
//
// Skipped: http(s)/mailto and other scheme links, links inside fenced code
// blocks, inline code spans and HTML comments, and anchors into files that
// are not Markdown (GitHub's `#L12` line anchors and the like).
//
// Prints `file:line: message` per problem and exits 1 if there are any.
//
// Usage:
//   node tools/check-doc-links.ts          # or: npm run lint:links

import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, statSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..');

const files = execFileSync('git', ['ls-files', '-z', '*.md'], { cwd: repoRoot, encoding: 'utf8' })
    .split('\0')
    .filter((f) => f && existsSync(join(repoRoot, f)));

/** One line of a Markdown file with code and comments blanked out. */
interface Line { n: number; text: string; raw: string }

/**
 * The lines of `src` that are Markdown prose: fenced code blocks are dropped,
 * and HTML comments are blanked. Inline code spans are kept here (headings
 * need their text); callers strip them where they must.
 */
function proseLines(src: string): Line[] {
    const out: Line[] = [];
    let fence: { ch: string; len: number } | null = null;
    let inComment = false;
    src.split('\n').forEach((raw, i) => {
        const fm = /^ {0,3}(`{3,}|~{3,})(.*)$/.exec(raw);
        if (fence) {
            if (fm && fm[1][0] === fence.ch && fm[1].length >= fence.len && fm[2].trim() === '') fence = null;
            return;
        }
        if (fm && !(fm[1][0] === '`' && fm[2].includes('`'))) {
            fence = { ch: fm[1][0], len: fm[1].length };
            return;
        }
        let text = raw;
        let result = '';
        while (text.length) {
            if (inComment) {
                const end = text.indexOf('-->');
                if (end < 0) { text = ''; break; }
                text = text.slice(end + 3);
                inComment = false;
            } else {
                const start = text.indexOf('<!--');
                if (start < 0) { result += text; break; }
                result += text.slice(0, start);
                text = text.slice(start + 4);
                inComment = true;
            }
        }
        out.push({ n: i + 1, text: result, raw });
    });
    return out;
}

/** Replace inline code spans with spaces of equal length (keeps offsets). */
function blankCodeSpans(s: string): string {
    return s.replace(/(`+)([\s\S]*?[^`])\1(?!`)/g, (m) => ' '.repeat(m.length));
}

/** The text GitHub renders for a heading's inline Markdown. */
function headingText(h: string): string {
    let s = h.replace(/\s+#+\s*$/, '').trim(); // closing #s
    // Code spans keep their content verbatim.
    const spans: string[] = [];
    s = s.replace(/(`+)([\s\S]*?[^`])\1(?!`)/g, (_m, _t, body: string) => {
        spans.push(body.trim());
        return `\u0000${spans.length - 1}\u0000`;
    });
    s = s.replace(/!\[([^\]]*)\]\([^)]*\)/g, '$1'); // images
    s = s.replace(/\[([^\]]*)\]\([^)]*\)/g, '$1'); // links
    s = s.replace(/\[([^\]]*)\]\[[^\]]*\]/g, '$1'); // reference links
    s = s.replace(/<[^>]+>/g, ''); // inline HTML
    s = s.replace(/\u0000(\d+)\u0000/g, (_m, i: string) => spans[Number(i)]);
    return s;
}

/** GitHub's heading slug: lowercase, drop punctuation, spaces to hyphens. */
function slug(text: string): string {
    return text
        .toLowerCase()
        .replace(/[^\p{L}\p{M}\p{N}\p{Pc} -]/gu, '')
        .replace(/ /g, '-');
}

const anchorCache = new Map<string, Set<string>>();

function anchorsOf(path: string): Set<string> {
    let set = anchorCache.get(path);
    if (set) return set;
    set = new Set();
    const counts = new Map<string, number>();
    const add = (base: string) => {
        const n = counts.get(base) ?? 0;
        counts.set(base, n + 1);
        set!.add(n === 0 ? base : `${base}-${n}`);
    };
    const lines = proseLines(readFileSync(path, 'utf8'));
    lines.forEach((line, i) => {
        const atx = /^ {0,3}#{1,6}(?:\s+(.*))?$/.exec(line.text);
        if (atx) add(slug(headingText(atx[1] ?? '')));
        else if (/^ {0,3}(=+|-+)\s*$/.test(line.text) && i > 0) {
            // Setext heading: the underline must follow a paragraph line with
            // no blank line between (a `---` after a blank line is a rule).
            const prev = lines[i - 1];
            if (prev.n === line.n - 1 && prev.text.trim() !== '' && !/^ {0,3}([-*_]\s*){3,}$/.test(prev.text)
                && !/^\s*([-*+]|\d+[.)])\s/.test(prev.text) && !/^ {0,3}(#|>|\|)/.test(prev.text)) {
                add(slug(headingText(prev.text)));
            }
        }
        for (const m of line.text.matchAll(/<a\s[^>]*\b(?:name|id)\s*=\s*["']([^"']+)["']/gi)) set!.add(m[1]);
        for (const m of line.text.matchAll(/<[a-z][a-z0-9]*\s[^>]*\bid\s*=\s*["']([^"']+)["']/gi)) set!.add(m[1]);
    });
    anchorCache.set(path, set);
    return set;
}

const problems: string[] = [];

for (const file of files) {
    const abs = join(repoRoot, file);
    for (const line of proseLines(readFileSync(abs, 'utf8'))) {
        const text = blankCodeSpans(line.text);
        const targets: string[] = [];
        // Inline links and images: [text](target "title") / [text](<target>)
        for (const m of text.matchAll(/\]\(\s*(<[^>]*>|[^)\s]+)(?:\s+(?:"[^"]*"|'[^']*'))?\s*\)/g)) {
            targets.push(m[1].replace(/^<|>$/g, ''));
        }
        // Reference definitions: [label]: target
        const def = /^ {0,3}\[[^\]]+\]:\s*(<[^>]*>|\S+)/.exec(text);
        if (def) targets.push(def[1].replace(/^<|>$/g, ''));
        // HTML src/href attributes
        for (const m of text.matchAll(/<(?:a|img)\s[^>]*\b(?:href|src)\s*=\s*["']([^"']+)["']/gi)) targets.push(m[1]);

        for (const target of targets) {
            if (/^[a-z][a-z0-9+.-]*:/i.test(target) || target.startsWith('//')) continue;
            const hash = target.indexOf('#');
            let pathPart = hash < 0 ? target : target.slice(0, hash);
            const frag = hash < 0 ? '' : target.slice(hash + 1);
            pathPart = pathPart.replace(/\?.*$/, '');
            try { pathPart = decodeURIComponent(pathPart); } catch { /* keep as written */ }
            const dest = pathPart === ''
                ? abs
                : pathPart.startsWith('/') ? join(repoRoot, pathPart) : resolve(dirname(abs), pathPart);
            const where = `${file}:${line.n}`;
            if (!existsSync(dest)) {
                problems.push(`${where}: missing target ${target}`);
                continue;
            }
            if (!relative(repoRoot, dest).split('/').every((p) => p !== '..')) {
                problems.push(`${where}: link leaves the repository: ${target}`);
                continue;
            }
            if (!frag || !dest.endsWith('.md') || statSync(dest).isDirectory()) continue;
            let anchor = frag;
            try { anchor = decodeURIComponent(frag); } catch { /* keep as written */ }
            if (!anchorsOf(dest).has(anchor) && !anchorsOf(dest).has(anchor.toLowerCase())) {
                problems.push(`${where}: no heading for #${frag} in ${relative(repoRoot, dest)}`);
            }
        }
    }
}

for (const p of problems) console.log(p);
if (problems.length) {
    console.error(`${problems.length} broken link${problems.length === 1 ? '' : 's'} in ${files.length} Markdown files`);
    process.exit(1);
}
console.log(`check-doc-links: ${files.length} Markdown files, no broken links`);
