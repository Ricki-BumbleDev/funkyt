<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="logo/mark-on-dark.svg">
    <img src="logo/mark.svg" alt="funkyt logo" width="96">
  </picture>
</p>

<h1 align="center">funkyt</h1>

<p align="center">A static site generator in one binary.</p>

funkyt renders Jinja templates and Markdown into multilingual HTML, bundles the site's scripts with Rolldown and its styles with Tailwind, and ships a small client runtime: links fetch the next page and morph it into the current one with idiomorph, pages are prefetched when a link is about to be followed, and interactive parts are web component islands that load only where they appear.

## Install

funkyt is a Rust program. With [rustup](https://rustup.rs) installed, from a clone of this repository:

```sh
cargo install --path .
```

funkyt downloads the Tailwind CLI on first use into the user's cache folder and checks it against its checksum, using the system's `curl`. `funkyt shoot` needs a Chrome: Playwright's headless shell, Chromium or Google Chrome, or the binary `CHROME_BIN` names.

## Commands

```sh
funkyt new my-site   # a new project to start from
funkyt dev           # serve on http://localhost:8080 and update open pages on every change
funkyt build         # write the site into dist/
funkyt check         # render every page in every language and check the links, messages and shots
funkyt shoot         # photograph pages into static/, with funkyt dev running; --changed takes only what is missing or out of date
funkyt render /en/   # print the HTML of the page at a URL
```

Every command looks for `funkyt.toml` in the current folder and the folders above it.

## A project

```
funkyt.toml        the site's name, origin, languages and settings
pages/             a template per page: pages/features.html is /features
templates/         layouts and macros the pages extend and import
content/<locale>/  Markdown pages, rendered into the layout their front matter names
locales/<code>.json  the messages of each language, in ICU MessageFormat
data/              JSON, TOML or YAML files, as data.<file name> in every template
elements/          one TypeScript or JavaScript file per custom element: elements/image-zoom.ts is <image-zoom>
styles/app.css     the Tailwind entry
static/            files served as they are
icons/             SVGs that add to or replace the built-in Font Awesome icons
```

`pages/index.html` is `/`, `pages/404.html` is the page for paths that are none. With more than one language every URL starts with the language's code (`/en/features`, `/de/features`) and the first language is the default; a site in one language has no prefix.

A page may start with YAML front matter between `---` lines. Its fields are in the template as `page.<field>`, and these mean something to funkyt:

- `order`: a number that sorts the page in the sitemap and in `llms.txt`.
- `dev: true`: only `funkyt dev` serves the page, for pages that are photographed rather than visited.
- `llms`: `page` (the default), `optional` or `skip`, the section of `llms.txt` the page is listed in.
- `layout`: for Markdown in `content/`, the template under `templates/` that renders it, with the Markdown as `page.content`.

An image in Markdown can be a template: `![Three steps](figures/steps.html)`, in a paragraph of its own, is replaced by what `templates/figures/steps.html` renders. The template gets the text in the brackets as `alt`, next to everything a page is rendered with, so an inline SVG or a piece of HTML can use `t()`, `icon()` and Tailwind like the rest of the site.

Every heading in a Markdown page gets an `id` made of its text (`## What’s new` is `#whats-new`), unless it names one itself: `## What’s new {#news}`. `page.headings` lists them for a table of contents, each with its `level`, `id` and `text`.

A code block that names its language (` ```ts `) comes out with a `<span>` around every token, and the project's styles give them their colors: `hl-comment`, `hl-string`, `hl-constant`, `hl-keyword`, `hl-function`, `hl-type`, `hl-tag`, `hl-attribute` and `hl-punctuation`. No JavaScript is involved. A language funkyt has no grammar for stays plain text.

## funkyt.toml

```toml
funkyt = "0.1"                       # the funkyt versions the project works with
name = "My site"
origin = "https://example.com"       # for canonical links, the sitemap and llms.txt
host = "netlify"                     # optional: writes _redirects and _headers

[[locales]]
code = "en"
name = "English"
og = "en_US"                         # any other field is in templates as locale.<field>

[tags]                               # the tags t_html fills in, and the element each becomes
strong = "strong"
highlight = 'span class="text-amber-500"'

[llms]                               # optional: writes llms.txt
note = "Every page is also in German."
title_suffix = " | My site"          # taken off every title

[tailwind]
version = "4.3.5"

[dev]
port = 8080

[[shoot]]                            # a page funkyt shoot photographs into static/
page = "/{locale}/dev/share-card"
file = "og/{locale}.png"
size = [1200, 630]
scale = 1.5                          # the page is laid out this many times smaller than the picture

[params]                             # anything else, as site.params in templates
```

### Pictures of pages

`funkyt shoot` writes a `.png` or a `.jpg`, whichever `file` ends in, or an `.ico` with one picture per side of `sizes = [16, 32]` instead of `size`. `{locale}` in `page` and `file` takes one picture per language. `{posts.slug}` takes one per entry of the list in `data/posts.yaml`, with the text of its `slug` filled in. The page is best picked by a fragment, so that a single `dev: true` page holds the cards of all entries and shows only the one the URL names, which CSS can tell by `:target`:

```toml
[[shoot]]
page = "/{locale}/dev/post-card#{posts.slug}"
file = "og/blog/{locale}/{posts.slug}.jpg"
size = [1200, 630]
```

`funkyt.lock` belongs in version control. It holds a hash of what each picture showed when it was taken: the HTML of the page, or of the element its fragment names, and the files in `static/` that it loads with `src`. If one of them changes, `funkyt check` names the pictures that are out of date and `funkyt shoot --changed` takes them again. A change in the styles alone goes unnoticed, so run `funkyt shoot` without `--changed` after one.

## Templates

Templates are [minijinja](https://docs.rs/minijinja), which follows Jinja2. Every page is rendered with:

- `site`: `name`, `origin` and `params`.
- `locale`: the language the page is rendered in, with `code`, `name`, `default` and the other fields of its `[[locales]]` entry. `locales` lists all of them.
- `page`: the front matter, `path` (`/features`, none for the 404 page), `url` (`/en/features`) and `source`.
- `data`: the files in `data/`.
- `funkyt.head`: the tags that load the styles and scripts, for the layout's `<head>`. `funkyt.dev` is true on the dev server.
- `build.year` and `build.date`.

And these functions and filters:

- `t("key", name=value)`: a message in the page's language, as text. `t_html("key", …)` fills in the tags `[tags]` defines and escapes everything else. A missing key, a missing argument or an unknown tag fails the render.
- `url("/features")`: the path in the page's language, `url("/features", locale="de")` in another.
- `absolute("/og/en.png")`: the URL with the origin.
- `icon("arrow-right", "h-3 w-3")`: an inline SVG: Font Awesome Free's solid icons by name, `regular/<name>` and `brands/<name>`, and the project's `icons/<name>.svg`.
- `markdown`: a filter that renders Markdown.

A child template's top-level `{% set %}` is visible in the layout it extends, so pages pass their title like this:

```jinja
{% extends "layout.html" %}
{% set title = t("features.title") %}
{% block main %}…{% endblock %}
```

The rendered HTML loses the whitespace that only lays out the templates, the way JSX does: whitespace that includes a line break is removed next to a tag, and lines of text are joined by a space. Whitespace within a line stays, and so does everything in `<pre>`, `<textarea>`, `<script>` and `<style>`. Keep each tag with its attributes on one line.

## Messages

`locales/<code>.json` holds the messages of a language, nested objects flattened into dotted keys. Every language has to have the same keys, and each message the same arguments and tags as in the default language; funkyt refuses to start otherwise.

```json
{ "hero": { "title": "Bread, baked <highlight>this morning</highlight>", "pages": "{count, plural, one {# page} other {# pages}}" } }
```

## Scripts and elements

Each file directly in `elements/` defines the custom element its name says, and the runtime loads it the first time its tag appears on a page; subfolders hold modules the elements share. `data-load="visible"` on the element waits until it is about to scroll into view, `data-load="idle"` until the page has loaded and the browser has time.

```ts
import { Island } from 'funkyt'

class ClickCounter extends Island {
  protected connected(): void {
    this.querySelector('button')?.addEventListener('click', () => { this.state = 'clicked' }, { signal: this.signal })
  }
}

customElements.define('click-counter', ClickCounter)
```

`funkyt` exports `Island`, `visit(url)`, `refresh()`, `prefetch(url)` and `onIdle(callback)`. Elements may import npm packages from `node_modules/`; Rolldown bundles them, splitting what elements share into chunks of their own. A package's CSS goes through Tailwind instead: `@import` it in `styles/app.css`.

Links to pages of the site are followed by fetching the page and morphing it into the current one, keeping the scroll position of what stays and the `data-state` of elements. That includes the page in another language, which keeps the scroll position too if the layout lists the languages as `<link rel="alternate" hreflang="…">`; an element that builds text in its script has to do so again in `beforeMorph`. `data-morph="false"` on a link or its ancestor makes it a full page load, `data-prefetch="false"` stops prefetching, and `data-prefetch="visible"` prefetches once the link scrolls into view.

## Styles

`styles/app.css` is the entry of the Tailwind CLI. Tell it where the class names are, since funkyt doesn't:

```css
@import 'tailwindcss' source(none);
@source '../pages';
@source '../templates';
@source '../elements';
```

Files that `url()` points to, such as fonts next to the CSS, are copied into `assets/` with a hash in their names. The runtime's progress bar takes its look from `--funkyt-progress` (a background) and `--funkyt-progress-height`.

## Build

`funkyt build` writes the site into `dist/`: every page in every language, `static/`, the scripts and styles under `assets/` with a hash in each name, `sitemap.xml`, `robots.txt` (unless `static/` has one) and `llms.txt` (with `[llms]`). With `host = "netlify"` it also writes `_redirects`, which sends a path without a language to the visitor's language, and `_headers`, which lets browsers cache `assets/` forever; `static/_headers` is added to it. The build fails if a page doesn't render or a link inside the site leads nowhere.

`sitemap.xml` lists every page in every language and repeats what the page's `<head>` says about it: each `<link rel="alternate" hreflang="…">` as another language of the page, and `<meta property="article:modified_time">`, or else `article:published_time`, as `<lastmod>`.

The runtime sets the `nf_lang` cookie to the language of the page last read, so Netlify's redirects pick it on the next visit, and the dev server follows the same rules.
