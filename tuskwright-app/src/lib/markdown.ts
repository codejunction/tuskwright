// Markdown from an agent, as HTML. The text is untrusted (it may quote a database or a web page),
// so raw HTML shows as text, links are only http(s) or mailto, and images show their alt text:
// nothing in it runs or loads. Code blocks get a frame the chat copies on click.
import { Marked } from 'marked';

const esc = (s: string) => s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

const md = new Marked({
  gfm: true,
  breaks: true,
  renderer: {
    html: ({ text }) => esc(text),
    image: ({ text }) => esc(text),
    link({ href, title, tokens }) {
      const inner = this.parser.parseInline(tokens);
      if (!/^(https?:|mailto:)/i.test(href)) return inner;
      return `<a href="${esc(href)}"${title ? ` title="${esc(title)}"` : ''}>${inner}</a>`;
    },
    code: ({ text, lang }) =>
      `<div class="code" title="Click to copy">${lang ? `<span class="lang">${esc(lang)}</span>` : ''}<pre><code>${esc(text)}</code></pre></div>`
  }
});

export const markdown = (text: string) => md.parse(text, { async: false }) as string;
