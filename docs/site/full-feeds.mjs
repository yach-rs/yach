import { existsSync } from 'node:fs';
import { readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

const outputDirectory = '.seite-dist';
const rssFeeds = ['feed.xml', 'blog/feed.xml'];
const atomFeeds = ['atom.xml', 'blog/atom.xml'];

const extractContent = (html) => {
  const marker = '<article id="document">';
  const start = html.indexOf(marker);
  if (start < 0) throw new Error('Post content container not found');

  const tags = /<\/?article(?:\s[^>]*)?>/gi;
  tags.lastIndex = start;
  let depth = 0;
  let contentStart;
  let match = tags.exec(html);
  while (match) {
    if (match[0].startsWith('</')) {
      depth -= 1;
      if (depth === 0) return html.slice(contentStart, match.index).trim();
    } else {
      depth += 1;
      if (depth === 1) contentStart = tags.lastIndex;
    }

    match = tags.exec(html);
  }

  throw new Error('Post content container is not closed');
};

const absolutizeUrls = (html, origin) =>
  html.replace(/\b(href|src)="(\/(?!\/)[^"]*)"/g, (_, attr, path) => `${attr}="${origin}${path}"`);

const toOutputPath = (url) => {
  const pathname = decodeURIComponent(new URL(url).pathname);
  return join(outputDirectory, `${pathname.replace(/^\//, '') || 'index'}.html`);
};

const readPostHtml = async (url) => {
  const html = await readFile(toOutputPath(url), 'utf8');
  const origin = new URL(url).origin;
  return absolutizeUrls(extractContent(html), origin).replaceAll(']]>', ']]&gt;');
};

async function replaceAsync(source, pattern, replace) {
  const matches = [...source.matchAll(pattern)];
  const replacements = await Promise.all(matches.map((match) => replace(match[0])));
  let offset = 0;

  for (let index = 0; index < matches.length; index += 1) {
    const match = matches[index];
    source = `${source.slice(0, match.index + offset)}${replacements[index]}${source.slice(match.index + offset + match[0].length)}`;
    offset += replacements[index].length - match[0].length;
  }

  return source;
}

const addFullRssContent = async (feedPath) => {
  if (!existsSync(feedPath)) return;

  let feed = await readFile(feedPath, 'utf8');
  if (!feed.includes('xmlns:content=')) {
    feed = feed.replace(
      '<rss version="2.0">',
      '<rss version="2.0" xmlns:content="http://purl.org/rss/1.0/modules/content/">',
    );
  }

  feed = await replaceAsync(feed, /<item>([\s\S]*?)<\/item>/g, async (item) => {
    if (item.includes('<content:encoded>')) return item;
    const link = item.match(/<link>(.*?)<\/link>/)?.[1];
    if (!link) throw new Error(`RSS item in ${feedPath} is missing a link`);

    const encoded = await readPostHtml(link);
    return item.replace('</item>', `<content:encoded><![CDATA[${encoded}]]></content:encoded></item>`);
  });

  await writeFile(feedPath, feed);
};

const addFullAtomContent = async (feedPath) => {
  if (!existsSync(feedPath)) return;

  let feed = await readFile(feedPath, 'utf8');

  feed = await replaceAsync(feed, /<entry>([\s\S]*?)<\/entry>/g, async (entry) => {
    if (entry.includes('<content type="html">')) return entry;
    const link =
      entry.match(/<link[^>]*href="([^"]+)"[^>]*rel="alternate"/)?.[1] ??
      entry.match(/<link[^>]*rel="alternate"[^>]*href="([^"]+)"/)?.[1] ??
      entry.match(/<id>(.*?)<\/id>/)?.[1];
    if (!link) throw new Error(`Atom entry in ${feedPath} is missing a link`);

    const encoded = await readPostHtml(link);
    return entry.replace('</entry>', `<content type="html"><![CDATA[${encoded}]]></content></entry>`);
  });

  await writeFile(feedPath, feed);
};

for (const feed of rssFeeds) {
  await addFullRssContent(join(outputDirectory, feed));
}

for (const feed of atomFeeds) {
  await addFullAtomContent(join(outputDirectory, feed));
}
