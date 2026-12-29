export default {
  fetch(req, env) {
    return env.RELEASES_WORKER.fetch(req);
  },
};
