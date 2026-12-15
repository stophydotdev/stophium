import { createHash } from "node:crypto";

type Result = { status: number; error: string } |
  { status: number; title: string; chars: number; excerpt: string; digest: string };

export function validate(status: number, title: string, text: string, expected: string): Result {
  if (/^(just a moment|security check|human verification|verify you are human)[.!…]*$/i.test(title.trim()) &&
      /verify (that )?you( are|'re) (a )?human|checking your browser|enable javascript and cookies to continue/i.test(text)) {
    return { status, error: "challenge" };
  }
  const index = text.toLowerCase().indexOf(expected.toLowerCase());
  if (index >= 0 && text.length >= 200) {
    const excerpt = text.slice(index, index + 160);
    return { status, title, chars: text.length, excerpt,
      digest: createHash("sha256").update(text).digest("hex") };
  }
  return { status, error: "content" };
}
