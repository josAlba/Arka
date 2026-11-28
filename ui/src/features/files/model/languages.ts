/** Which syntax the editor uses for a file name (SDD §14.12). Pure. */

export type EditorLanguage =
  | 'php' | 'javascript' | 'typescript' | 'json' | 'yaml' | 'toml' | 'env' | 'nginx' | 'apache'
  | 'sql' | 'markdown' | 'shell' | 'css' | 'html' | 'xml' | 'python' | 'dockerfile'
  /** `.arkaignore` / `.gitignore` (SDD §6.3.2): rules highlighted and checked live. */
  | 'arkaignore'
  | 'plain';

const BY_EXTENSION: Record<string, EditorLanguage> = {
  php: 'php', phtml: 'php', inc: 'php',
  js: 'javascript', mjs: 'javascript', cjs: 'javascript', jsx: 'javascript',
  ts: 'typescript', tsx: 'typescript', mts: 'typescript',
  json: 'json', jsonc: 'json', webmanifest: 'json', lock: 'json',
  yml: 'yaml', yaml: 'yaml', neon: 'yaml',
  toml: 'toml',
  env: 'env', ini: 'env', cnf: 'env', properties: 'env', conf: 'nginx',
  sql: 'sql',
  md: 'markdown', markdown: 'markdown',
  sh: 'shell', bash: 'shell', zsh: 'shell', profile: 'shell',
  css: 'css', scss: 'css', less: 'css',
  html: 'html', htm: 'html', twig: 'html', blade: 'html', vue: 'html',
  xml: 'xml', svg: 'xml', xsd: 'xml', plist: 'xml',
  py: 'python',
};

const BY_NAME: Record<string, EditorLanguage> = {
  '.htaccess': 'apache', 'httpd.conf': 'apache', 'apache2.conf': 'apache',
  'nginx.conf': 'nginx',
  '.bashrc': 'shell', '.zshrc': 'shell', '.profile': 'shell', '.bash_profile': 'shell',
  dockerfile: 'dockerfile', 'composer.lock': 'json', '.env': 'env', '.editorconfig': 'env',
  '.arkaignore': 'arkaignore', '.gitignore': 'arkaignore',
};

export function languageOf(name: string): EditorLanguage {
  const lower = name.toLowerCase();
  const exact = BY_NAME[lower];
  if (exact) return exact;
  if (lower.startsWith('.env')) return 'env';
  if (lower.startsWith('dockerfile')) return 'dockerfile';
  if (/^(sites-(available|enabled)|conf\.d)$/.test(lower)) return 'nginx';
  const dot = lower.lastIndexOf('.');
  if (dot === -1) return 'plain';
  return BY_EXTENSION[lower.slice(dot + 1)] ?? 'plain';
}

/** The explorer opens these in the editor with a double click (others: quick look first). */
export function looksTextual(name: string): boolean {
  if (languageOf(name) !== 'plain') return true;
  return /\.(txt|log|csv|tsv|cfg|rc|service|timer|list|pub)$/i.test(name) || !name.includes('.');
}
