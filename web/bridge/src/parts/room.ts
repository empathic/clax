// The `room` capability's page side: loaded once the site's declaration
// grants `room` to the page's first use("room") (the polyfill) or use of
// `clax.room`, never with the other capabilities' members. Its socket is the
// `origin` part's (caps/room-socket.ts).
export { ROOM_METHODS, roomNamespace } from "../caps/room";
