const officialPages = new Set([
  'https://www.getartcraft.com/apps/filmcraft',
  'https://www.getartcraft.com/apps/effectcraft',
  'https://www.gimp.org/downloads/',
  'https://github.com/k2-fsa/sherpa-onnx/releases/tag/v1.12.39',
  'https://huggingface.co/csukuangfj/vits-melo-tts-zh_en/tree/a0d5c6a264c0ef92d70d8661d8cc502d79627cd6',
  'https://k2-fsa.github.io/sherpa/onnx/tts/all/Chinese-English/kokoro-multi-lang-v1_1.html',
  'https://k2-fsa.github.io/sherpa/onnx/tts/all/English/kitten-nano-en-v0_2.html',
]);

function engineDownloadHandler(openInBrowser) {
  return ({ url }) => {
    if (officialPages.has(url)) openInBrowser(url);
    // Even a permitted destination never gets a CutBot renderer or its session.
    return { action: 'deny' };
  };
}

module.exports = { engineDownloadHandler };
