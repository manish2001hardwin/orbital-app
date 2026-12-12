// Resume / job-description file readers. Everything happens locally in the window.
import * as pdfjs from "pdfjs-dist";
import workerUrl from "pdfjs-dist/build/pdf.worker.min.mjs?url";

pdfjs.GlobalWorkerOptions.workerSrc = workerUrl;

async function pdfToText(file: File): Promise<string> {
  const data = new Uint8Array(await file.arrayBuffer());
  const doc = await pdfjs.getDocument({ data }).promise;
  const pages: string[] = [];
  for (let i = 1; i <= doc.numPages; i++) {
    const page = await doc.getPage(i);
    const content = await page.getTextContent();
    let line = "";
    for (const item of content.items) {
      if (!("str" in item)) continue;
      line += item.str;
      line += item.hasEOL ? "\n" : " ";
    }
    pages.push(line);
  }
  return pages.join("\n");
}

async function docxToText(file: File): Promise<string> {
  const mammoth = await import("mammoth/mammoth.browser");
  const res = await mammoth.extractRawText({ arrayBuffer: await file.arrayBuffer() });
  return res.value;
}

/** Collapse the whitespace noise that PDF/DOCX extraction produces. */
export function tidy(text: string): string {
  return text
    .replace(/\r/g, "")
    .replace(/[ \t]+\n/g, "\n")
    .replace(/[ \t]{2,}/g, " ")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

export async function readDocument(file: File): Promise<string> {
  const name = file.name.toLowerCase();
  let raw: string;
  if (name.endsWith(".pdf")) raw = await pdfToText(file);
  else if (name.endsWith(".docx")) raw = await docxToText(file);
  else if (name.endsWith(".txt") || name.endsWith(".md") || file.type.startsWith("text/")) raw = await file.text();
  else throw new Error("Unsupported file type. Use PDF, DOCX, TXT or MD — or paste the text.");
  const text = tidy(raw);
  if (text.length < 20) {
    throw new Error("No text found in that file (scanned PDF?). Paste the text instead.");
  }
  return text;
}
