# The parent's other threads are dead in a forked child, and joining one
# answers at once.
thread = Thread.new { sleep }
Process.wait(fork { p thread.alive?, thread.status, Thread.list.size, thread.value })
p thread.alive?
__END__
false
false
1
nil
true
