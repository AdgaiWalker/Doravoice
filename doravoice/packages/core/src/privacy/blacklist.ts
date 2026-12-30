const BLACKLISTED_BUNDLE_PREFIXES: readonly string[] = [
  'com.agilebits.onepassword',
  'com.1password.',
  'com.apple.keychainaccess',
  'com.apple.passwords',
  'com.bitwarden.desktop',
  'com.lastpass.lastpass',
  'com.dashlane.',
  'com.keepassxc.',
  'org.keepassx.',
];

const BLACKLISTED_PROCESS_NAMES: readonly string[] = [
  '1password',
  '1password 7',
  '1password 8',
  'bitwarden',
  'keychain access',
  'keychainaccess',
  'passwords',
  'keepassxc',
  'keepassx',
  'lastpass',
  'dashlane',
];

export function isBlacklistedApp(appId: string, processName?: string): boolean {
  const lowerId = (appId ?? '').trim().toLowerCase();
  if (lowerId.length > 0) {
    for (const prefix of BLACKLISTED_BUNDLE_PREFIXES) {
      if (lowerId === prefix || lowerId.startsWith(prefix)) {
        return true;
      }
    }
  }

  const lowerProc = (processName ?? '').trim().toLowerCase().replace(/\.(exe|app)$/i, '');
  if (lowerProc.length > 0) {
    for (const name of BLACKLISTED_PROCESS_NAMES) {
      if (lowerProc === name || lowerProc.startsWith(`${name} `) || lowerProc.startsWith(`${name}-`)) {
        return true;
      }
    }
  }

  return false;
}
