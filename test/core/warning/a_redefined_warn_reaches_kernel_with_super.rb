# `super` out of a redefined `Warning#warn` prints, and does not call the
# redefinition again.
$stderr = $stdout
module Warning
  def warn(*args, **options)
    print "seen: "
    super
  end
end
warn "once"
Kernel.instance_method(:warn).bind(Warning).call("straight out")
__END__
seen: once
straight out
