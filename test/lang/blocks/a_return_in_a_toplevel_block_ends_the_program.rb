# A `return` in a block written at the top level ends the program, through any
# method the block was given to; one in a class body has nowhere to go.
class Body
  begin
    [1].each { return }
  rescue LocalJumpError => e
    p e.message, e.reason
  end
end
def th = Thread.new { Thread.current.report_on_exception = false; return 1 }.join
begin
  th
rescue LocalJumpError => e
  p e.message
end
def fib = Fiber.new { return 1 }.resume
begin
  fib
rescue LocalJumpError => e
  p e.message
end
def given
  [1].each { return p(:not_mine) if block_given? && false }
  yield
  p :not_reached
end
at_exit { p :exit }
given { [2].each { return } }
p :not_reached
__END__
"unexpected return"
:return
"unexpected return"
"unexpected return"
:exit
