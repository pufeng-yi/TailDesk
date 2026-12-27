import * as React from 'react';
import * as Primitive from '@radix-ui/react-switch';
import {cn} from '../../lib/utils';
export const Switch=React.forwardRef<React.ElementRef<typeof Primitive.Root>,React.ComponentPropsWithoutRef<typeof Primitive.Root>>(({className,...props},ref)=><Primitive.Root className={cn('sh-switch',className)} {...props} ref={ref}><Primitive.Thumb className="sh-switch-thumb"/></Primitive.Root>);
Switch.displayName='Switch';
