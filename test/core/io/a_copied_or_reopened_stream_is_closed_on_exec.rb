# `dup`, `clone` and `reopen` make a descriptor no child process inherits,
# whatever the flag of the one they were given. The standard three stay open.
f = File.open(__FILE__)
g = File.open(__FILE__)
f.close_on_exec = false
p f.dup.close_on_exec?, f.clone.close_on_exec?, f.close_on_exec?
f.reopen(g)
p f.close_on_exec?
f.close_on_exec = false
f.reopen(__FILE__)
p f.close_on_exec?
$stdin.reopen("/dev/null")
p $stdin.close_on_exec?, $stdin.dup.close_on_exec?
__END__
true
true
false
true
true
false
true
