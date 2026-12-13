// Reading themes and the stylesheet injected into book pages.

export const THEMES = {
  light: { label: 'Paper', bg: '#fbfaf7', fg: '#1d1d1f', link: '#9a5b13', dark: false },
  sepia: { label: 'Sepia', bg: '#f4ecd8', fg: '#3b2f22', link: '#9a3412', dark: false },
  vellum: { label: 'Vellum', bg: '#e9dfc6', fg: '#2a2216', link: '#8e2f2f', dark: false },
  green: { label: 'Library green', bg: '#1d3a32', fg: '#e8dfc8', link: '#d4a95e', dark: true },
  dark: { label: 'Dark', bg: '#1f2125', fg: '#d6d6d6', link: '#fdba74', dark: true },
  lamplight: { label: 'Lamplight', bg: '#1c1610', fg: '#e0b878', link: '#c98a4a', dark: true },
  black: { label: 'Black', bg: '#000000', fg: '#c8c8c8', link: '#fdba74', dark: true },
}

export const THEME_ORDER = ['light', 'sepia', 'vellum', 'green', 'dark', 'lamplight', 'black', 'custom']

// Highlight colours, chosen to read on light and dark pages alike.
export const HIGHLIGHT_COLORS = {
  yellow: { label: 'Brass', color: '#e8b64a' },
  green: { label: 'Sage', color: '#7fbf7a' },
  blue: { label: 'Sky', color: '#6fa8e0' },
  pink: { label: 'Rose', color: '#e5809c' },
}

const FONT_URL = name => new URL(`../fonts/${name}`, import.meta.url).href

// Reading fonts shipped with the app. @font-face rules go into every book page.
const fontFaces = () => `
@font-face { font-family: "BB Literata"; src: url("${FONT_URL('literata-latin-opsz-normal.woff2')}") format("woff2"); font-weight: 200 900; font-style: normal; }
@font-face { font-family: "BB Literata"; src: url("${FONT_URL('literata-latin-opsz-italic.woff2')}") format("woff2"); font-weight: 200 900; font-style: italic; }
@font-face { font-family: "Atkinson Hyperlegible"; src: url("${FONT_URL('atkinson-hyperlegible-latin-400-normal.woff2')}") format("woff2"); font-weight: 400; font-style: normal; }
@font-face { font-family: "Atkinson Hyperlegible"; src: url("${FONT_URL('atkinson-hyperlegible-latin-400-italic.woff2')}") format("woff2"); font-weight: 400; font-style: italic; }
@font-face { font-family: "Atkinson Hyperlegible"; src: url("${FONT_URL('atkinson-hyperlegible-latin-700-normal.woff2')}") format("woff2"); font-weight: 700; font-style: normal; }
@font-face { font-family: "Atkinson Hyperlegible"; src: url("${FONT_URL('atkinson-hyperlegible-latin-700-italic.woff2')}") format("woff2"); font-weight: 700; font-style: italic; }
`

export const FONTS = [
  ['', 'Publisher default'],
  ['"BB Literata", Georgia, serif', 'Literata'],
  // The next values match what 0.2.0 saved, so existing choices carry over.
  ["Georgia, 'Iowan Old Style', 'Palatino Linotype', serif", 'Serif'],
  ["system-ui, -apple-system, 'Segoe UI', Roboto, sans-serif", 'Sans'],
  ["'Atkinson Hyperlegible', Verdana, sans-serif", 'Atkinson Hyperlegible'],
  ["ui-monospace, 'Cascadia Code', Menlo, monospace", 'Mono'],
]

/** Relative luminance and WCAG contrast ratio of two #rrggbb colours. */
export function contrast(a, b) {
  const lum = hex => {
    const n = parseInt(hex.slice(1), 16)
    const ch = [n >> 16, (n >> 8) & 255, n & 255].map(v => {
      v /= 255
      return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4
    })
    return 0.2126 * ch[0] + 0.7152 * ch[1] + 0.0722 * ch[2]
  }
  const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p)
  return (x + 0.05) / (y + 0.05)
}

const isHex = v => /^#[0-9a-f]{6}$/i.test(v ?? '')

/** The theme in effect, after "match system" and custom colours. */
export function resolveTheme(s, systemDark) {
  const key = s.autoTheme ? (systemDark ? s.nightTheme : s.dayTheme) : s.theme
  if (key === 'custom') {
    const bg = isHex(s.customBg) ? s.customBg : '#fbfaf7'
    const fg = isHex(s.customFg) ? s.customFg : '#1d1d1f'
    const dark = contrast(bg, '#000000') < contrast(bg, '#ffffff')
    return { key, label: 'Custom', bg, fg, link: dark ? '#d4a95e' : '#8e2f2f', dark }
  }
  return { key, ...(THEMES[key] ?? THEMES.light) }
}

export function bookCSS(s, t) {
  const para = Number(s.paraSpacing) || 0
  const letter = Number(s.letterSpacing) || 0
  const word = Number(s.wordSpacing) || 0
  return `
  @namespace epub "http://www.idpf.org/2007/ops";
  ${fontFaces()}
  html { color-scheme: ${t.dark ? 'dark' : 'light'}; }
  html, body { background: ${t.bg} !important; color: ${t.fg} !important; }
  body { font-size: ${s.size}px !important; ${s.font ? `font-family: ${s.font} !important;` : ''} }
  ${s.font ? `p, div, span, li, blockquote, dd, dt, td, th, a, em, i, b, strong, cite { font-family: inherit !important; }` : ''}
  p, li, blockquote, dd {
    line-height: ${s.lineHeight} !important;
    text-align: ${s.justify ? 'justify' : 'start'};
    hyphens: ${s.hyphenate ? 'auto' : 'manual'};
    -webkit-hyphens: ${s.hyphenate ? 'auto' : 'manual'};
    widows: 2; orphans: 2;
  }
  ${para ? `p + p { margin-top: ${para}em !important; }` : ''}
  ${letter ? `body, body * { letter-spacing: ${letter}em !important; }` : ''}
  ${word ? `body, body * { word-spacing: ${word}em !important; }` : ''}
  ${s.bolder ? `body, body * { -webkit-text-stroke: ${t.dark ? '.35px' : '.3px'} currentColor; }` : ''}
  [align="center"] { text-align: center; } [align="right"] { text-align: right; }
  a:link, a:visited { color: ${t.link}; }
  img, svg { max-width: 100%; height: auto; }
  pre { white-space: pre-wrap !important; }
  ${t.dark ? `img { filter: brightness(${t.key === 'lamplight' ? '.78) sepia(.25' : '.9'}); }` : ''}
  aside[epub|type~="endnote"], aside[epub|type~="footnote"],
  aside[epub|type~="note"], aside[epub|type~="rearnote"] { display: none; }
  ::selection { background: ${t.dark ? 'rgb(212 169 94 / .4)' : 'rgb(164 121 58 / .3)'}; }
  ::highlight(bb-tts) { background: ${t.dark ? 'rgb(212 169 94 / .35)' : 'rgb(164 121 58 / .28)'}; }
  `
}
