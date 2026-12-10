import { readdir, readFile, writeFile } from 'node:fs/promises'

const tag = process.env.RELEASE_TAG
const repository = process.env.GH_REPO
const config = JSON.parse(await readFile('src-tauri/tauri.conf.json', 'utf8'))
if (!tag || tag !== `v${config.version}` || !repository) throw new Error('Release tag and app version do not match')

const signatures = await readdir('signatures')
const patterns = {
  'windows-x86_64': /_x64-setup\.exe\.sig$/,
  'darwin-aarch64': /\.app\.tar\.gz\.sig$/,
  'linux-x86_64': /_amd64\.AppImage\.sig$/,
}
const platforms = {}
for (const [platform, pattern] of Object.entries(patterns)) {
  const matches = signatures.filter(name => pattern.test(name))
  if (matches.length !== 1) throw new Error(`Expected one signature for ${platform}, found ${matches.length}`)
  const signature = (await readFile(`signatures/${matches[0]}`, 'utf8')).trim()
  if (!signature) throw new Error(`Empty signature for ${platform}`)
  const asset = matches[0].slice(0, -4)
  platforms[platform] = {
    signature,
    url: `https://github.com/${repository}/releases/download/${encodeURIComponent(tag)}/${encodeURIComponent(asset)}`,
  }
}
const releaseNotes = await readFile(`.github/release-notes/${tag}.md`, 'utf8').then(
  text => text.trim(),
  error => {
    if (error.code !== 'ENOENT') throw error
    return ''
  },
)
await writeFile('latest.json', JSON.stringify({
  version: config.version,
  notes: releaseNotes || `LocalDevBridge ${tag}`,
  pub_date: new Date().toISOString(),
  platforms,
}, null, 2) + '\n')
