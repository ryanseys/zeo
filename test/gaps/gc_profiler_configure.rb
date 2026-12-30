# ruby 4.1 adds `GC::Profiler.configure`.
p GC::Profiler.method(:configure).parameters
p GC::Profiler.configure
__END__
[[:rest]]
nil
