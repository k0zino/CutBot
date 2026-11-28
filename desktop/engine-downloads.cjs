const officialPages = new Set([
  'https://www.getartcraft.com/apps/filmcraft',
  'https://www.getartcraft.com/apps/effectcraft',
]);

function engineDownloadHandler(openInBrowser) {
  return ({ url }) => {
    if (officialPages.has(url)) openInBrowser(url);
    // Even a permitted destination never gets a CutBot renderer or its session.
    return { action: 'deny' };
  };
}

module.exports = { engineDownloadHandler };
