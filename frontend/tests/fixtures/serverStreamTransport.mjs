import assert from "node:assert/strict";
import { Code, ConnectError } from "@connectrpc/connect";

export const streams = [];
export const errorCode = (error) => error.code;

export const serverApi = {
  streamServerInfo(ip, signal) {
    let read;

    function finish() {
      read?.resolve({ done: true });
      read = undefined;
    }

    signal.addEventListener("abort", finish, { once: true });
    streams.push({
      ip,
      signal,
      push(value) {
        assert.ok(read, "stream must be waiting for a response");
        read.resolve({ value, done: false });
        read = undefined;
      },
      disconnect() {
        assert.ok(read, "stream must be waiting before disconnect");
        read.reject(new ConnectError("synthetic disconnect", Code.Unavailable));
        read = undefined;
      },
    });

    return {
      [Symbol.asyncIterator]() {
        return this;
      },
      next() {
        if (signal.aborted) return Promise.resolve({ done: true });
        read = Promise.withResolvers();
        return read.promise;
      },
      return() {
        finish();
        return Promise.resolve({ done: true });
      },
    };
  },
};
