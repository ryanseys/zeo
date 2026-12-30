# ruby 4.1 moves `Monitor` into the core as `Thread::Monitor`. `Monitor` and
# `MonitorMixin::ConditionVariable` stay as other names for it.
p Thread::Monitor, Monitor.equal?(Thread::Monitor)
p Thread::Monitor::ConditionVariable
p $LOADED_FEATURES.grep(/monitor/).size
require "monitor"
p Monitor.new.new_cond.class
p MonitorMixin::ConditionVariable.equal?(Thread::Monitor::ConditionVariable)
__END__
Thread::Monitor
true
Thread::Monitor::ConditionVariable
2
Thread::Monitor::ConditionVariable
true
