"""Conversations on top of `asyncore`. Python had this until 3.12."""

import asyncore
from collections import deque


class async_chat(asyncore.dispatcher):
    ac_in_buffer_size = ac_out_buffer_size = 65536

    def __init__(self, sock=None, map=None):
        self.ac_in_buffer = b""
        self.incoming = []
        self.producer_fifo = deque()
        self.terminator = None
        asyncore.dispatcher.__init__(self, sock, map)

    def collect_incoming_data(self, data):
        raise NotImplementedError("must be implemented in subclass")

    def _collect_incoming_data(self, data):
        self.incoming.append(data)

    def _get_data(self):
        data = b"".join(self.incoming)
        self.incoming.clear()
        return data

    def found_terminator(self):
        raise NotImplementedError("must be implemented in subclass")

    def set_terminator(self, term):
        self.terminator = term.encode("latin-1") if isinstance(term, str) else term

    def get_terminator(self):
        return self.terminator

    def handle_read(self):
        data = self.recv(self.ac_in_buffer_size)
        self.ac_in_buffer += data.encode("latin-1") if isinstance(data, str) else data
        while self.ac_in_buffer:
            end = self.terminator
            if not end:
                data, self.ac_in_buffer = self.ac_in_buffer, b""
                self.collect_incoming_data(data)
            elif isinstance(end, int):
                data, self.ac_in_buffer = self.ac_in_buffer[:end], self.ac_in_buffer[end:]
                self.collect_incoming_data(data)
                self.terminator = end - len(data)
                if not self.terminator:
                    self.found_terminator()
            else:
                data, found, rest = self.ac_in_buffer.partition(end)
                if not found:
                    # The end may have come only in part.
                    keep = next((n for n in range(len(end) - 1, 0, -1) if data.endswith(end[:n])), 0)
                    data, self.ac_in_buffer = data[: len(data) - keep], data[len(data) - keep :]
                    if data:
                        self.collect_incoming_data(data)
                    return
                self.ac_in_buffer = rest
                if data:
                    self.collect_incoming_data(data)
                self.found_terminator()

    def push(self, data):
        self.producer_fifo.append(data.encode("utf-8") if isinstance(data, str) else bytes(data))
        self.initiate_send()

    def push_with_producer(self, producer):
        self.producer_fifo.append(producer)
        self.initiate_send()

    def close_when_done(self):
        self.producer_fifo.append(None)
        self.initiate_send()

    def writable(self):
        return bool(self.producer_fifo) or not self.connected

    def handle_write(self):
        self.initiate_send()

    def initiate_send(self):
        while self.producer_fifo and self.connected:
            first = self.producer_fifo.popleft()
            if first is None:
                self.handle_close()
                return
            if hasattr(first, "more"):
                data = first.more()
                if not data:
                    continue
                self.producer_fifo.appendleft(first)
                first = data.encode("utf-8") if isinstance(data, str) else data
            if not first:
                continue
            n = self.send(first)
            if n < len(first):
                self.producer_fifo.appendleft(first[n:])
                return

    def discard_buffers(self):
        self.ac_in_buffer = b""
        self.incoming.clear()
        self.producer_fifo.clear()


class simple_producer:
    def __init__(self, data, buffer_size=512):
        self.data, self.size = data, buffer_size

    def more(self):
        data, self.data = self.data[: self.size], self.data[self.size :]
        return data
