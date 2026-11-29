$ErrorActionPreference = 'Stop'

Remove-Item `
  "build/revo-root" `
  -Recurse `
  -Force `
  -ErrorAction SilentlyContinue
New-Item `
  -ItemType Directory `
  -Force `
  "build/revo-root" | Out-Null
