import { Fragment, ReactNode, useState } from "react";

// Marker the backend asks the model to emit before its resume-evidence list.
export const SOURCES_MARKER = "<<SOURCES>>";

const BULLET = /^\s*([-*•]|\d+[.)])\s+/;

/** Keep at most `max` bullets outside code blocks; some models ignore the length rule. */
export function capBullets(text: string, max = 5): string {
  const out: string[] = [];
  let inCode = false;
  let count = 0;
  let capped = false;
  for (const line of text.split("\n")) {
    if (line.trimStart().startsWith("```")) {
      inCode = !inCode;
      out.push(line);
      continue;
    }
    if (inCode) {
      out.push(line);
      continue;
    }
    if (BULLET.test(line)) {
      count++;
      if (count > max) {
        capped = true;
        continue;
      }
    } else if (capped && line.trim()) {
      continue; // stray prose after the limit
    }
    out.push(line);
  }
  return out.join("\n").trimEnd();
}

/** Split streamed text into the visible answer and (possibly partial) evidence. */
export function splitAnswer(raw: string): { answer: string; sources: string[] } {
  const i = raw.indexOf(SOURCES_MARKER);
  if (i === -1) {
    // Hide a partially-streamed marker such as "<<SOUR" at the very end.
    for (let n = Math.min(SOURCES_MARKER.length - 1, raw.length); n >= 1; n--) {
      if (raw.endsWith(SOURCES_MARKER.slice(0, n))) {
        return { answer: capBullets(raw.slice(0, raw.length - n).trimEnd()), sources: [] };
      }
    }
    return { answer: capBullets(raw.trimEnd()), sources: [] };
  }
  const seen = new Set<string>();
  const sources = raw
    .slice(i + SOURCES_MARKER.length)
    .split("\n")
    .map((l) => l.trim().replace(/^[-•*]\s*/, "").trim())
    // Models sometimes repeat the marker at the end; it must never show up as a chip.
    .filter((l) => l && l.toLowerCase() !== "none" && !l.includes(SOURCES_MARKER))
    .filter((l) => (seen.has(l) ? false : (seen.add(l), true)));
  return { answer: capBullets(raw.slice(0, i).trimEnd()), sources };
}

const KEYWORDS = new Set(
  ("def class return if elif else for while in not and or is import from as with try except finally raise yield lambda pass break continue " +
    "fn let mut const var function new this super extends implements interface type enum struct impl pub use mod match async await " +
    "public private protected static void int long float double bool boolean string char null None True False true false nil").split(" "),
);
const BUILTINS = new Set("print len range list dict set tuple str Vec String Option Result Some Ok Err Map Array Object console".split(" "));

type Tok = { text: string; cls?: string };

function tokenize(line: string): Tok[] {
  const out: Tok[] = [];
  const re = /(#.*$|\/\/.*$)|("(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*')|(\b\d+(?:\.\d+)?\b)|([A-Za-z_][A-Za-z0-9_]*)|(\s+|.)/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(line))) {
    if (m[1]) out.push({ text: m[1], cls: "t-comment" });
    else if (m[2]) out.push({ text: m[2], cls: "t-string" });
    else if (m[3]) out.push({ text: m[3], cls: "t-number" });
    else if (m[4]) {
      const w = m[4];
      if (KEYWORDS.has(w)) out.push({ text: w, cls: "t-keyword" });
      else if (BUILTINS.has(w)) out.push({ text: w, cls: "t-builtin" });
      else if (/^[A-Z]/.test(w)) out.push({ text: w, cls: "t-class" });
      else if (line.slice(re.lastIndex).startsWith("(")) out.push({ text: w, cls: "t-fn" });
      else out.push({ text: w });
    } else out.push({ text: m[5] });
  }
  return out;
}

function CodeCard({ lang, code }: { lang: string; code: string }) {
  const [copied, setCopied] = useState(false);
  const lines = code.replace(/\n$/, "").split("\n");
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(code.replace(/\n$/, ""));
      setCopied(true);
      setTimeout(() => setCopied(false), 1200);
    } catch {
      /* clipboard unavailable */
    }
  };
  return (
    <div className="code-card">
      <div className="code-head">
        <span className="code-label">
          <span className="code-icon">〈/〉</span> CODE
        </span>
        <span className="code-tools">
          <button onClick={copy}>{copied ? "Copied" : "Copy"}</button>
          {lang && <span className="code-lang">{lang}</span>}
        </span>
      </div>
      <pre className="code-body">
        {lines.map((l, i) => (
          <div key={i}>
            <span className="ln">{i + 1}</span>
            {tokenize(l).map((t, j) => (
              <span key={j} className={t.cls}>
                {t.text}
              </span>
            ))}
          </div>
        ))}
      </pre>
    </div>
  );
}

function inline(text: string): ReactNode[] {
  const parts: ReactNode[] = [];
  const re = /(\*\*[^*]+\*\*|`[^`]+`)/g;
  let last = 0;
  let m: RegExpExecArray | null;
  let k = 0;
  while ((m = re.exec(text))) {
    if (m.index > last) parts.push(text.slice(last, m.index));
    const tok = m[0];
    if (tok.startsWith("**")) parts.push(<strong key={k++}>{tok.slice(2, -2)}</strong>);
    else parts.push(<code key={k++} className="inline-code">{tok.slice(1, -1)}</code>);
    last = m.index + tok.length;
  }
  if (last < text.length) parts.push(text.slice(last));
  return parts;
}

function Prose({ text }: { text: string }) {
  const blocks = text.split(/\n{2,}/).filter((b) => b.trim());
  return (
    <>
      {blocks.map((b, i) => {
        const lines = b.split("\n");
        const isList = lines.every((l) => /^\s*([-*•]|\d+[.)])\s+/.test(l));
        if (isList) {
          return (
            <ul key={i} className="list">
              {lines.map((l, j) => (
                <li key={j}>{inline(l.replace(/^\s*([-*•]|\d+[.)])\s+/, ""))}</li>
              ))}
            </ul>
          );
        }
        return (
          <p key={i}>
            {lines.map((l, j) => (
              <Fragment key={j}>
                {j > 0 && <br />}
                {inline(l)}
              </Fragment>
            ))}
          </p>
        );
      })}
    </>
  );
}

/** Render model output: prose, lists, inline code and fenced code cards. Never uses innerHTML. */
export function Rich({ text }: { text: string }) {
  const nodes: ReactNode[] = [];
  const re = /```([\w+#-]*)\n([\s\S]*?)(?:```|$)/g;
  let last = 0;
  let m: RegExpExecArray | null;
  let k = 0;
  while ((m = re.exec(text))) {
    if (m.index > last) nodes.push(<Prose key={k++} text={text.slice(last, m.index)} />);
    nodes.push(<CodeCard key={k++} lang={m[1]} code={m[2]} />);
    last = m.index + m[0].length;
    if (m[0].length === 0) re.lastIndex++;
  }
  if (last < text.length) nodes.push(<Prose key={k++} text={text.slice(last)} />);
  return <>{nodes}</>;
}
