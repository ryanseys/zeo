# A failing system call is reported with the C function CRuby made it from and
# the stream's path, and with neither for a stream that has no path.
PATH = __FILE__
def t
  yield
rescue Exception => e
  puts "#{e.class}: #{e.message.sub(PATH, "PATH").sub(/fd:\d+/, "fd:N")}"
end

r, w = IO.pipe
t { r.seek(0) }
t { r.pos }
t { r.pos = 3 }
t { r.rewind }
t { r.sysseek 0 }
t { r.pread 3, 0 }
t { w.pwrite "x", 0 }
t { r.fcntl 9999 }

f = File.open(PATH)
t { f.seek(-5) }
t { f.pos = -1 }
t { f.seek(0, 99) }
t { f.sysseek(-1) }

d = File.open("/")
t { d.read }
t { d.gets }
t { d.sysread 3 }
t { d.readpartial 3 }
t { d.read 3 }
t { d.getc }
t { d.eof? }
t { d.pread 3, 0 }
t { File.read("/") }
t { File.read("/nonex") }
t { File.write("/", "x") }
t { IO.sysopen("/nonex") }
t { IO.new(9999) }
t { IO.for_fd(r.fileno, "w", autoclose: false) }

t { w.read }
t { f.write 3 }
t { p f.write("") }
f.close
t { f.read }
t { f.fileno }
t { f.close_read }

r.close
t { w.write "x" }
__END__
Errno::ESPIPE: Illegal seek
Errno::ESPIPE: Illegal seek
Errno::ESPIPE: Illegal seek
Errno::ESPIPE: Illegal seek
Errno::ESPIPE: Illegal seek
Errno::ESPIPE: Illegal seek
Errno::ESPIPE: Illegal seek
Errno::EINVAL: Invalid argument
Errno::EINVAL: Invalid argument @ rb_io_seek - PATH
Errno::EINVAL: Invalid argument @ rb_io_set_pos - PATH
Errno::EINVAL: Invalid argument @ rb_io_seek - PATH
Errno::EINVAL: Invalid argument @ rb_io_sysseek - PATH
Errno::EISDIR: Is a directory @ io_fread - /
Errno::EISDIR: Is a directory @ io_fillbuf - fd:N /
Errno::EISDIR: Is a directory @ rb_io_sysread - /
Errno::EISDIR: Is a directory @ io_getpartial - /
Errno::EISDIR: Is a directory @ io_fread - /
Errno::EISDIR: Is a directory @ io_fillbuf - fd:N /
Errno::EISDIR: Is a directory @ io_fillbuf - fd:N /
Errno::EISDIR: Is a directory @ rb_io_pread - /
Errno::EISDIR: Is a directory @ io_fread - /
Errno::ENOENT: No such file or directory @ rb_sysopen - /nonex
Errno::EISDIR: Is a directory @ rb_sysopen - /
Errno::ENOENT: No such file or directory @ rb_sysopen - /nonex
Errno::EBADF: Bad file descriptor
Errno::EINVAL: Invalid argument
IOError: not opened for reading
IOError: not opened for writing
0
IOError: closed stream
IOError: closed stream
Errno::EPIPE: Broken pipe
