"""What `hashlib` replaced in Python 2.5."""

from hashlib import md5

new = md5
digest_size, blocksize = 16, 1
