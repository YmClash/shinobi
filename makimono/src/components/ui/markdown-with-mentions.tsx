"use client";

// ═══════════════════════════════════════════════════════════════
// MarkdownWithMentions — Phase 43-D (Description MR en Markdown) 📝
//
// ReactMarkdown + remark-gfm + remark-breaks (un `\n` = saut de ligne,
// comportement GitHub) + plugin local `remarkValidatedMentions` :
// - seuls les nœuds `text` sont transformés → jamais dans `code`,
//   `inlineCode` ni à l'intérieur d'un lien (zéro faux positif `@babel`) ;
// - seuls les handles validés par le backend (AST Rust) deviennent des liens ;
// - `@user@domain` (que GFM transforme en lien mailto) est récupéré.
//
// Sécurité : PAS de `rehype-raw` → le HTML brut n'est jamais interprété ;
// `urlTransform` par défaut de react-markdown (bloque `javascript:`).
// ═══════════════════════════════════════════════════════════════

import Link from "next/link";
import ReactMarkdown, { type Components, type Options } from "react-markdown";
import remarkBreaks from "remark-breaks";
import remarkGfm from "remark-gfm";
import { MENTION_RE } from "@/components/ui/mention-renderer";

// ── Plugin remark : mentions validées ────────────────────────

/** Sous-ensemble mdast manipulé par le plugin (sans dépendance de types). */
interface MdNode {
  type: string;
  value?: string;
  url?: string;
  children?: MdNode[];
  data?: { hProperties?: Record<string, unknown> };
}

/** Nœuds dont on ne touche jamais le contenu. */
const SKIP = new Set(["inlineCode", "code", "link", "linkReference", "definition", "html"]);

function mentionNode(handle: string): MdNode {
  const at = handle.indexOf("@");
  const remote = at > 0;
  return {
    type: "link",
    url: remote ? `https://${handle.slice(at + 1)}/@${handle.slice(0, at)}` : `/${handle}`,
    children: [{ type: "text", value: `@${handle}` }],
    data: {
      hProperties: {
        className: ["mention-link", remote ? "mention-link-remote" : "mention-link-local"],
        title: remote ? `Profil fédéré: ${handle}` : `Profil de ${handle}`,
      },
    },
  };
}

/** Découpe un texte en texte + liens de mention (handles validés uniquement). */
function splitMentions(value: string, validated: Set<string>): MdNode[] {
  const out: MdNode[] = [];
  let last = 0;
  const re = new RegExp(MENTION_RE.source, "g");
  let m: RegExpExecArray | null;
  while ((m = re.exec(value)) !== null) {
    const handle = m[2];
    if (!validated.has(handle)) continue;
    const start = m.index + m[0].indexOf("@");
    if (start > last) out.push({ type: "text", value: value.slice(last, start) });
    out.push(mentionNode(handle));
    last = start + m[1].length;
  }
  if (last === 0) return [{ type: "text", value }];
  if (last < value.length) out.push({ type: "text", value: value.slice(last) });
  return out;
}

/** GFM autolink : `@alice@mastodon.social` → texte « …@ » + lien mailto. */
function federatedFromMailto(prev: MdNode | undefined, link: MdNode, validated: Set<string>): string | null {
  if (!prev || prev.type !== "text" || !prev.value?.endsWith("@")) return null;
  const email = link.url?.startsWith("mailto:") ? link.url.slice(7) : null;
  if (!email || !validated.has(email)) return null;
  // Le « @ » doit ouvrir un mot (début ou espace/ponctuation avant).
  const before = prev.value.slice(0, -1);
  if (before && !/[\s(\[{]$/.test(before)) return null;
  return email;
}

function walk(node: MdNode, validated: Set<string>) {
  if (!node.children || SKIP.has(node.type)) return;
  const out: MdNode[] = [];
  for (const child of node.children) {
    if (child.type === "text" && child.value) {
      out.push(...splitMentions(child.value, validated));
      continue;
    }
    if (child.type === "link") {
      const prev = out[out.length - 1];
      const fed = federatedFromMailto(prev, child, validated);
      if (fed && prev?.value) {
        prev.value = prev.value.slice(0, -1);
        if (!prev.value) out.pop();
        out.push(mentionNode(fed));
        continue;
      }
    }
    walk(child, validated);
    out.push(child);
  }
  node.children = out;
}

type RemarkPlugin = NonNullable<Options["remarkPlugins"]>[number];

function remarkValidatedMentions(options: { validated: Set<string> }) {
  return (tree: MdNode) => {
    if (options.validated.size > 0) walk(tree, options.validated);
  };
}

// ── Rendu des liens ──────────────────────────────────────────

const components: Components = {
  // `node` (AST hast) est retiré pour ne pas finir en attribut DOM.
  // eslint-disable-next-line @typescript-eslint/no-unused-vars
  a({ node: _node, href, children, ...rest }) {
    if (href && href.startsWith("/") && !href.startsWith("//")) {
      return (
        <Link href={href} {...rest}>
          {children}
        </Link>
      );
    }
    return (
      <a href={href} target="_blank" rel="noopener noreferrer nofollow" {...rest}>
        {children}
      </a>
    );
  },
};

// ── Composant ────────────────────────────────────────────────

interface MarkdownWithMentionsProps {
  /** Corps Markdown (description, commentaire…). */
  text: string;
  /** Handles validés par le backend (AST-aware). Absent → aucune mention linkifiée. */
  validatedMentions?: string[];
  /** Classe additionnelle du conteneur. */
  className?: string;
}

export function MarkdownWithMentions({ text, validatedMentions, className }: MarkdownWithMentionsProps) {
  if (!text) return null;
  const validated = new Set(validatedMentions ?? []);
  const plugins: RemarkPlugin[] = [
    remarkGfm,
    remarkBreaks,
    [remarkValidatedMentions, { validated }] as unknown as RemarkPlugin,
  ];
  return (
    <div className={`shinobi-markdown${className ? ` ${className}` : ""}`}>
      <ReactMarkdown remarkPlugins={plugins} components={components}>
        {text}
      </ReactMarkdown>
    </div>
  );
}
