# exit in a thread is not that thread's failure: the main thread unwinds with
# the SystemExit, so its ensure runs, and nothing is reported.
at_exit { puts "status #{$!.status}" }
begin
  Thread.new { exit 3 }.join
  sleep
  puts "not reached"
ensure
  puts "ensure"
end
__END__
ensure
status 3
#@ exit 3
