// Unit tests never reach a server: a request a test did not mock fails at
// once, instead of happy-dom trying the network and reporting it late.
globalThis.fetch = () => Promise.reject(new TypeError('no network in unit tests'));
