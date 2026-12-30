# An exception reported by one at_exit handler is not printed again as the
# cause of the next, nor when the program's own exception is reported last.
at_exit { raise "three" }
at_exit { raise "two" }
raise "one"
__END__
#@ stderr
core/process/at_exit_reports_each_cause_once.rb:4:in 'block in <main>': two (RuntimeError)
core/process/at_exit_reports_each_cause_once.rb:3:in 'block in <main>': three (RuntimeError)
core/process/at_exit_reports_each_cause_once.rb:5:in '<main>': one (RuntimeError)
#@ exit 1
