// Checks that the page's engine gives byte for byte what the command-line
// program gives, on every text of the benchmark set and a few awkward ones.
//
//   cargo build --release            (in the repository root)
//   sh web/build.sh
//   node web/test.mjs
import { execFileSync } from 'node:child_process'
import { readFileSync, readdirSync, statSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { loadSteno } from './steno.js'
import { countTokens } from './dist/tokenizer.js'

const here = dirname(fileURLToPath(import.meta.url))
const root = join(here, '..')
const binary = process.env.DEEMUK || join(root, 'target', 'release', process.platform === 'win32' ? 'deemuk.exe' : 'deemuk')
const steno = await loadSteno(readFileSync(join(here, 'dist', 'steno.wasm')), countTokens)

function filesUnder(folder) {
  return readdirSync(folder).flatMap((name) => {
    const path = join(folder, name)
    return statSync(path).isDirectory() ? filesUnder(path) : [path]
  })
}

const cli = (args, input) =>
  execFileSync(binary, args, { input, maxBuffer: 64 << 20 }).toString('utf8')

const listing = Array.from({ length: 60 }, (_, i) => `/srv/app/releases/current/public/assets/img_${i}.png\n`).join('')
const awkward = {
  'empty': '',
  'one line': 'hello\n',
  'a listing': listing,
  'no final newline': listing.trimEnd(),
  'windows line ends': listing.replaceAll('\n', '\r\n'),
  'special token text': listing.replaceAll('img_', '<|endoftext|>_'),
  'already packed': steno.pack(listing).text,
  'marker in the text': listing.replaceAll('img_3', '§3'),
  'not only ASCII': listing.replaceAll('assets', 'größe/日本語/🙂'),
}

const texts = [
  ...filesUnder(join(root, 'bench', 'corpus')).sort().map((path) => [path.slice(root.length + 1), readFileSync(path, 'utf8')]),
  ...Object.entries(awkward),
]

let failed = 0
let packedCount = 0
for (const [name, text] of texts) {
  const problems = []
  for (const checksum of [true, false]) {
    const page = steno.pack(text, { checksum })
    const expected = cli(checksum ? ['pack'] : ['pack', '--no-checksum'], text)
    if (page.text !== expected) problems.push(`pack differs from the command line (checksum ${checksum})`)
    const back = steno.unpack(page.text)
    if (back.text !== text) problems.push(`unpack does not give the original back (checksum ${checksum}): ${back.error ?? ''}`)
    if (checksum && page.changed && !page.why) packedCount += 1
    if (page.tokensBefore !== countTokens(text)) problems.push('tokens before are wrong')
    if (page.tokensAfter !== countTokens(page.text)) problems.push('tokens after are wrong')
  }
  if (problems.length) {
    failed += 1
    console.log(`FAIL ${name}\n  ${problems.join('\n  ')}`)
  }
}
const broken = steno.unpack('[steno:3 §] note\n§1=/a\n\n§2/b\n')
if (!broken.error) {
  failed += 1
  console.log('FAIL damaged packed text was restored without an error')
}
console.log(`${texts.length} texts, ${packedCount} packed, ${failed} failed`)
process.exit(failed ? 1 : 0)
