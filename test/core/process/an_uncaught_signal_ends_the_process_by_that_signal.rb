# The parent must see the signal, not an exit status, and at_exit still runs.
at_exit { puts "at_exit ran" }
trap("EXIT") { puts "trap EXIT ran" }
begin
  Process.kill(:TERM, Process.pid)
  sleep 10
ensure
  puts "ensure ran"
end
__END__
ensure ran
trap EXIT ran
at_exit ran
#@ signal 15
